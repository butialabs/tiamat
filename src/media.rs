//! Runs the external media tools: ffmpeg/ffprobe on open files or presigned URLs (never user
//! paths), and gifsicle on GIF bytes through a pipe.

use std::fs::File;
use std::process::Stdio;
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::Semaphore;

use crate::ctx::Ctx;
use crate::error::Error;
use crate::imagetype::Type;

pub struct FFmpeg {
    pub bin: String,
    pub probe: String,
    pub temp_dir: String,
    /// gifsicle binary, when installed: GIF to GIF resizes stay in the palette.
    pub gifsicle: Option<String>,
    sem: Semaphore,
}

/// One gifsicle run: an optional source crop, then an exact resize.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GifOps {
    /// x, y, width, height in source pixels.
    pub crop: Option<(i32, i32, i32, i32)>,
    pub width: i32,
    pub height: i32,
    pub flip_h: bool,
    pub flip_v: bool,
    pub strip: bool,
}

impl GifOps {
    pub fn args(&self) -> Vec<String> {
        let mut a: Vec<String> = ["--no-warnings", "--no-ignore-errors", "-O1"]
            .map(String::from)
            .to_vec();
        if self.strip {
            a.extend(["--no-comments", "--no-names", "--no-extensions"].map(String::from));
        }
        // gifsicle crops first, then flips, then resizes, whatever the argument order.
        if let Some((x, y, w, h)) = self.crop {
            a.push(format!("--crop={x},{y}+{w}x{h}"));
        }
        if self.flip_h {
            a.push("--flip-horizontal".into());
        }
        if self.flip_v {
            a.push("--flip-vertical".into());
        }
        a.push(format!("--resize={}x{}", self.width, self.height));
        a.push("-".into());
        a
    }
}

/// An open file or a URL. `format` pins the demuxer so playlists (HLS, concat) cannot open nested URLs.
#[derive(Default, Clone)]
pub struct Input {
    pub file: Option<Arc<File>>,
    pub url: String,
    pub format: String,
}

/// Maps a detected video type to its ffmpeg demuxer.
pub fn demuxer(t: &str) -> &'static str {
    match t {
        "mp4" | "mov" => "mov",
        "webm" => "matroska",
        _ => "",
    }
}

impl Input {
    pub fn args(&self) -> Vec<String> {
        let mut a: Vec<String> = Vec::new();
        if !self.format.is_empty() {
            a.extend(["-f".into(), self.format.clone()]);
        }
        if self.file.is_some() {
            a.extend(["-protocol_whitelist", "file,pipe", "-i", "/dev/fd/3"].map(String::from));
            return a;
        }
        // Only the protocol stack needed for the presigned URL itself.
        let wl = if self.url.starts_with("http://") {
            "http,tcp"
        } else {
            "https,tls,tcp,crypto"
        };
        a.extend(["-protocol_whitelist", wl, "-rw_timeout", "15000000", "-i"].map(String::from));
        a.push(self.url.clone());
        a
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ProbeResult {
    pub duration: f64,
    pub width: i32,
    pub height: i32,
}

impl FFmpeg {
    pub fn new(bin: &str, probe: &str, temp_dir: &str, workers: usize) -> Self {
        FFmpeg {
            bin: bin.into(),
            probe: probe.into(),
            temp_dir: temp_dir.into(),
            gifsicle: None,
            sem: Semaphore::new(workers.max(1)),
        }
    }

    /// Enables gifsicle when `bin` runs; an empty path or a missing binary leaves it off.
    pub fn with_gifsicle(mut self, bin: &str) -> Self {
        self.gifsicle = (!bin.is_empty()
            && std::process::Command::new(bin)
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success()))
        .then(|| bin.to_owned());
        self
    }

    /// Resizes a GIF without leaving its palette. The caller already holds a CPU worker,
    /// so this does not wait for the ffmpeg slots.
    pub async fn gifsicle(&self, ctx: &Ctx, data: &[u8], ops: &GifOps) -> Result<Vec<u8>, Error> {
        let Some(bin) = &self.gifsicle else {
            return Err(Error::Unsupported);
        };
        exec(
            ctx,
            bin,
            &Input::default(),
            &ops.args(),
            Some(data),
            256 << 20,
        )
        .await
    }

    async fn run(
        &self,
        ctx: &Ctx,
        bin: &str,
        input: &Input,
        args: &[String],
        stdin: Option<&[u8]>,
        max_out: usize,
    ) -> Result<Vec<u8>, Error> {
        let _permit = tokio::select! {
            p = self.sem.acquire() => p.map_err(Error::internal)?,
            _ = ctx.done() => return Err(ctx.err().err().unwrap_or(Error::Canceled)),
        };
        exec(ctx, bin, input, args, stdin, max_out).await
    }
}

/// Runs one tool with a clean environment. The context kills it; max_out (0 = none) bounds stdout.
async fn exec(
    ctx: &Ctx,
    bin: &str,
    input: &Input,
    args: &[String],
    stdin: Option<&[u8]>,
    max_out: usize,
) -> Result<Vec<u8>, Error> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    if let Some(f) = &input.file {
        use std::os::fd::AsRawFd;
        let fd = f.as_raw_fd();
        // SAFETY: dup2 and fcntl are async-signal-safe; this runs in the child between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                // dup2(3, 3) is a no-op that keeps FD_CLOEXEC, so clear it by hand.
                let r = if fd == 3 {
                    libc::fcntl(3, libc::F_SETFD, 0)
                } else {
                    libc::dup2(fd, 3)
                };
                if r < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| Error::Internal(format!("{bin}: {e}")))?;
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let si = child.stdin.take();
    let feed = async move {
        if let (Some(mut w), Some(data)) = (si, stdin) {
            // A broken pipe means ffmpeg stopped early; its exit status tells why.
            let _ = w.write_all(data).await;
        }
    };
    let read_out = async move {
        let mut out = Vec::new();
        let mut chunk = vec![0u8; 64 << 10];
        loop {
            let n = so.read(&mut chunk).await?;
            if n == 0 {
                return Ok::<_, std::io::Error>((out, false));
            }
            if max_out > 0 && out.len() + n > max_out {
                return Ok((out, true));
            }
            out.extend_from_slice(&chunk[..n]);
        }
    };
    let read_err = async move {
        let mut s = Vec::new();
        let _ = (&mut se).take(64 << 10).read_to_end(&mut s).await;
        s
    };
    let work = async {
        let ((), out, err) = tokio::join!(feed, read_out, read_err);
        let status = child.wait().await;
        (out, err, status)
    };
    let (out, err, status) = tokio::select! {
        r = work => r,
        _ = ctx.done() => return Err(ctx.err().err().unwrap_or(Error::Canceled)),
    };
    let (out, overflow) = out?;
    let status = status?;
    if overflow {
        return Err(Error::Internal(format!("{bin}: output too large")));
    }
    if !status.success() {
        let mut msg = String::from_utf8_lossy(&err).trim().to_string();
        if !input.url.is_empty() {
            // Never leak presigned URLs into errors.
            msg = msg.replace(&input.url, "<source>");
            if let Some(i) = input.url.find('?') {
                msg = msg.replace(&input.url[..i], "<source>");
            }
        }
        msg.truncate(msg.floor_char_boundary(300));
        return Err(Error::Internal(format!("{bin}: {status}: {msg}")));
    }
    Ok(out)
}

impl FFmpeg {
    pub async fn probe_video(&self, ctx: &Ctx, input: &Input) -> Result<ProbeResult, Error> {
        let mut args: Vec<String> = [
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "format=duration:stream=width,height",
            "-of",
            "json",
        ]
        .map(String::from)
        .to_vec();
        // ffprobe takes the input as a positional argument, not -i.
        args.extend(input.args().into_iter().filter(|a| a != "-i"));
        let out = self
            .run(ctx, &self.probe, input, &args, None, 1 << 20)
            .await?;
        #[derive(serde::Deserialize)]
        struct Stream {
            #[serde(default)]
            width: i32,
            #[serde(default)]
            height: i32,
        }
        #[derive(serde::Deserialize, Default)]
        struct Format {
            #[serde(default)]
            duration: String,
        }
        #[derive(serde::Deserialize)]
        struct Out {
            #[serde(default)]
            streams: Vec<Stream>,
            #[serde(default)]
            format: Format,
        }
        let r: Out = serde_json::from_slice(&out)
            .map_err(|e| Error::Internal(format!("ffprobe output: {e}")))?;
        let s = r
            .streams
            .first()
            .ok_or_else(|| Error::Internal("no video stream".into()))?;
        Ok(ProbeResult {
            duration: r.format.duration.parse().unwrap_or(0.0),
            width: s.width,
            height: s.height,
        })
    }

    /// One PNG frame at `at` seconds (the first frame if past the end).
    pub async fn frame(&self, ctx: &Ctx, input: &Input, at: f64) -> Result<Vec<u8>, Error> {
        let extract = |t: f64| {
            let mut args: Vec<String> = ["-v", "error", "-nostdin", "-ss"]
                .map(String::from)
                .to_vec();
            args.push(format!("{t:.3}"));
            args.extend(input.args());
            args.extend(
                [
                    "-frames:v",
                    "1",
                    "-an",
                    "-sn",
                    "-dn",
                    "-f",
                    "image2pipe",
                    "-c:v",
                    "png",
                    "pipe:1",
                ]
                .map(String::from),
            );
            args
        };
        // The child shares the file offset (dup2), so each run starts from the beginning.
        let rewind = || {
            if let Some(f) = &input.file {
                use std::io::Seek;
                let _ = (&**f).seek(std::io::SeekFrom::Start(0));
            }
        };
        rewind();
        let mut png = self
            .run(ctx, &self.bin, input, &extract(at), None, 128 << 20)
            .await?;
        if png.is_empty() && at > 0.0 {
            rewind();
            png = self
                .run(ctx, &self.bin, input, &extract(0.0), None, 128 << 20)
                .await?;
        }
        if png.is_empty() {
            return Err(Error::BadSource("could not extract a video frame".into()));
        }
        Ok(png)
    }

    /// Encodes raw RGB24 frames into an H.264 MP4 or a VP9 WebM.
    pub async fn encode_video(
        &self,
        ctx: &Ctx,
        kind: Type,
        rgb: &[u8],
        width: i32,
        height: i32,
        fps: f64,
    ) -> Result<Vec<u8>, Error> {
        let (codec, container): (&[&str], &str) = match kind {
            Type::Mp4 => (
                &[
                    "-c:v",
                    "libx264",
                    "-preset",
                    "veryfast",
                    "-crf",
                    "23",
                    "-movflags",
                    "+faststart",
                ],
                "mp4",
            ),
            Type::WebM => (
                // Realtime VP9: a few times faster than the default good deadline, close in size.
                &[
                    "-c:v",
                    "libvpx-vp9",
                    "-b:v",
                    "0",
                    "-crf",
                    "34",
                    "-deadline",
                    "realtime",
                    "-cpu-used",
                    "8",
                    "-row-mt",
                    "1",
                ],
                "webm",
            ),
            _ => return Err(Error::Unsupported),
        };
        // A file, not a pipe: the muxers seek back to write the index (faststart, cues).
        let tmp = tempfile::Builder::new()
            .prefix("tiamat-")
            .suffix(&format!(".{container}"))
            .tempfile_in(&self.temp_dir)?;
        let name = tmp.path().to_string_lossy().into_owned();
        let mut args: Vec<String> = [
            "-v", "error", "-nostdin", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s",
        ]
        .map(String::from)
        .to_vec();
        args.push(format!("{width}x{height}"));
        args.push("-framerate".into());
        args.push(format!("{fps:.3}"));
        args.extend(["-i", "pipe:0", "-an"].map(String::from));
        args.extend(codec.iter().map(|s| s.to_string()));
        args.extend(["-pix_fmt", "yuv420p", "-f", container].map(String::from));
        args.push(name.clone());
        self.run(ctx, &self.bin, &Input::default(), &args, Some(rgb), 0)
            .await?;
        Ok(tokio::fs::read(&name).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_args_pin_demuxer_and_protocols() {
        let i = Input {
            url: "https://bucket.s3.example/k.mp4?X-Amz-Credential=AKIA".into(),
            format: demuxer("mp4").into(),
            ..Default::default()
        };
        let a = i.args();
        let f = a.iter().position(|x| x == "-f").unwrap();
        assert_eq!(a[f + 1], "mov");
        let wl = &a[a.iter().position(|x| x == "-protocol_whitelist").unwrap() + 1];
        assert!(!wl.contains("file") && !wl.contains("http,"), "{wl}");
        let a = Input {
            url: "http://minio:9000/k.mp4".into(),
            ..Default::default()
        }
        .args();
        assert!(a.contains(&"http,tcp".to_string()));
        let f = File::open("/dev/null").unwrap();
        let a = Input {
            file: Some(Arc::new(f)),
            format: demuxer("webm").into(),
            ..Default::default()
        }
        .args();
        assert!(a.contains(&"matroska".to_string()) && a.contains(&"file,pipe".to_string()));
    }

    // ffprobe/ffmpeg stderr must never carry the presigned URL into errors.
    #[tokio::test]
    async fn run_redacts_input_url() {
        let f = FFmpeg::new("sh", "sh", "/tmp", 1);
        let url = "https://s3.internal/bucket/key.mp4?X-Amz-Credential=AKIADUMMY";
        let input = Input {
            url: url.into(),
            ..Default::default()
        };
        let args = vec![
            "-c".to_string(),
            format!("echo \"error opening {url}\" >&2; exit 1"),
        ];
        let err = f
            .run(&Ctx::background(), "sh", &input, &args, None, 0)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            !err.contains("AKIADUMMY") && !err.contains("s3.internal"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn run_limits_output() {
        let f = FFmpeg::new("sh", "sh", "/tmp", 1);
        let args = vec!["-c".to_string(), "head -c 100000 /dev/zero".to_string()];
        assert!(
            f.run(
                &Ctx::background(),
                "sh",
                &Input::default(),
                &args,
                None,
                1000
            )
            .await
            .is_err()
        );
        let ok = f
            .run(&Ctx::background(), "sh", &Input::default(), &args, None, 0)
            .await
            .unwrap();
        assert_eq!(ok.len(), 100000);
    }
}
