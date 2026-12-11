//! SVG sanitization: removes scripts, event handlers, external references, comments,
//! DOCTYPE and blank text.

use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};

fn dangerous_element(local: &str) -> bool {
    matches!(
        local.to_ascii_lowercase().as_str(),
        "script" | "foreignobject" | "iframe" | "embed" | "object" | "audio" | "video" | "handler" | "listener"
            // SMIL animation can rewrite attributes (e.g. href) after sanitization.
            | "animate" | "set" | "animatemotion" | "animatetransform" | "animatecolor"
    )
}

/// A few HTML entities beyond XML's five, resolved in text and attributes.
fn html_entity(name: &str) -> Option<&'static str> {
    if let Some(v) = quick_xml::escape::resolve_predefined_entity(name) {
        return Some(v);
    }
    Some(match name {
        "nbsp" => "\u{a0}",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "hellip" => "…",
        "mdash" => "—",
        "ndash" => "–",
        "laquo" => "«",
        "raquo" => "»",
        "deg" => "°",
        "middot" => "·",
        "times" => "×",
        _ => return None,
    })
}

/// Escapes text for XML: &, <, >, quotes, and tab/newline/carriage return as character references.
fn escape(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            _ => out.push(c),
        }
    }
}

fn local_name(qname: &str) -> &str {
    qname.rsplit_once(':').map_or(qname, |(_, l)| l)
}

fn safe_attr(name: &str, value: &str) -> bool {
    let name = local_name(name).to_ascii_lowercase();
    if name.starts_with("on") {
        return false;
    }
    let v: String = value.split_whitespace().collect::<String>().to_lowercase();
    if v.contains("javascript:") || v.contains("vbscript:") || v.contains("expression(") {
        return false;
    }
    if matches!(name.as_str(), "href" | "src" | "action" | "formaction") {
        // Only same-document references and inline raster images.
        return v.starts_with('#')
            || [
                "data:image/png",
                "data:image/jpeg",
                "data:image/gif",
                "data:image/webp",
            ]
            .iter()
            .any(|p| v.starts_with(p));
    }
    !(name == "style" && (v.contains("url(http") || v.contains("url(//") || v.contains("@import")))
}

pub fn sanitize_svg(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut r = Reader::from_reader(input);
    {
        let c = r.config_mut();
        c.check_end_names = false;
        c.expand_empty_elements = true;
        c.trim_text(false);
    }
    let mut out = String::with_capacity(input.len());
    let mut skip = 0usize; // depth inside a removed element
    let mut saw_root = false;
    let mut text = String::new();
    let mut buf = Vec::new();
    loop {
        let ev = r.read_event_into(&mut buf).map_err(|e| e.to_string())?;
        if !matches!(ev, Event::Text(_) | Event::GeneralRef(_)) {
            push_text(&mut out, &text);
            text.clear();
        }
        match ev {
            Event::Eof => break,
            Event::Start(e) => {
                let qname = e.name().as_ref().to_owned();
                if skip > 0 || dangerous_element(local_name(&qname)) {
                    skip += 1;
                    continue;
                }
                saw_root = true;
                out.push('<');
                out.push_str(&qname);
                for a in e.attributes().with_checks(false) {
                    let a = a.map_err(|e| e.to_string())?;
                    let name = a.key.as_ref().to_owned();
                    let value =
                        match a.normalized_value_with(XmlVersion::Implicit1_0, 8, html_entity) {
                            Ok(v) => v.into_owned(),
                            Err(_) => a.value.clone().into_owned(),
                        };
                    if !safe_attr(&name, &value) {
                        continue;
                    }
                    out.push(' ');
                    out.push_str(&name);
                    out.push_str("=\"");
                    escape(&mut out, &value);
                    out.push('"');
                }
                out.push('>');
            }
            Event::End(e) => {
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                out.push_str("</");
                out.push_str(e.name().as_ref());
                out.push('>');
            }
            Event::Text(t) if skip == 0 => text.push_str(&t.html_content()),
            Event::GeneralRef(g) if skip == 0 => match g.resolve_char_ref() {
                Ok(Some(c)) => text.push(c),
                _ => match html_entity(&g) {
                    Some(v) => text.push_str(v),
                    None => {
                        text.push('&');
                        text.push_str(&g);
                        text.push(';');
                    }
                },
            },
            Event::CData(t) if skip == 0 => push_text(&mut out, &t),
            Event::Decl(_) if out.is_empty() => {
                out.push_str(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
            }
            // Comments, processing instructions and DOCTYPE (ENTITY) are dropped.
            _ => {}
        }
        buf.clear();
    }
    if !saw_root {
        return Err("not an SVG document".into());
    }
    Ok(out.into_bytes())
}

fn push_text(out: &mut String, s: &str) {
    if s.trim().is_empty() {
        return;
    }
    let l = s.to_lowercase();
    if l.contains("@import") || l.contains("javascript:") {
        return;
    }
    escape(out, s);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes() {
        let input = r##"<?xml version="1.0"?>
<!DOCTYPE svg [<!ENTITY xxe SYSTEM "file:///etc/passwd">]>
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" onload="alert(1)">
  <!-- secret comment -->
  <script>alert(1)</script>
  <SCRIPT>alert(2)</SCRIPT>
  <style>@import url(https://evil.example/x.css);</style>
  <rect width="10" height="10" onclick="x()" style="fill:red"/>
  <a xlink:href="javascript:alert(3)"><circle r="2"/></a>
  <a href=" java&#x09;script:alert(4)">t</a>
  <image href="https://evil.example/p.png"/>
  <image href="data:image/png;base64,AAAA"/>
  <use href="#ok"/>
  <foreignObject><iframe src="x"/></foreignObject>
  <text>A &amp; B &copy;</text>
</svg>"##;
        let out = String::from_utf8(sanitize_svg(input.as_bytes()).unwrap()).unwrap();
        for bad in [
            "script",
            "onload",
            "onclick",
            "javascript",
            "evil.example",
            "iframe",
            "foreignobject",
            "entity",
            "secret comment",
            "@import",
        ] {
            assert!(
                !out.to_lowercase().contains(bad),
                "still contains {bad}:\n{out}"
            );
        }
        for good in [
            r#"<rect width="10" height="10" style="fill:red">"#,
            r##"href="#ok""##,
            "data:image/png;base64,AAAA",
            "xmlns:xlink=",
            "A &amp; B ©",
        ] {
            assert!(out.contains(good), "lost {good}:\n{out}");
        }
        assert!(out.starts_with("<?xml"));
    }

    #[test]
    fn entity_split_text_is_checked_whole() {
        let input = r#"<svg><style>@im&#112;ort url(x)</style><text>java&#115;cript:x</text><text>a &lt; b &unknown;</text></svg>"#;
        let out = String::from_utf8(sanitize_svg(input.as_bytes()).unwrap()).unwrap();
        assert!(!out.contains("import") && !out.contains("cript"), "{out}");
        assert!(out.contains("a &lt; b &amp;unknown;"), "{out}");
    }

    #[test]
    fn rejects_garbage() {
        assert!(sanitize_svg(b"just text").is_err());
    }

    #[test]
    fn fixture_is_cleaned() {
        let data = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/testdata/site-local/samples/evil.svg"
        ))
        .unwrap();
        let out = String::from_utf8(sanitize_svg(&data).unwrap())
            .unwrap()
            .to_lowercase();
        assert!(!out.contains("<script") && !out.contains("onload"), "{out}");
    }
}
