//! Detects IPTC/C2PA "AI generated" labels and rebuilds them as minimal XMP.

use serde::Serialize;

const IPTC_VOCAB: &str = "http://cv.iptc.org/newscodes/digitalsourcetype/";

/// AI-related IPTC digital source types, most specific first.
const AI_TYPES: [&str; 3] = [
    "compositeWithTrainedAlgorithmicMedia",
    "trainedAlgorithmicMedia",
    "algorithmicMedia",
];

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Label {
    pub generated: bool,
    /// IPTC digital source type.
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// The source carried a C2PA manifest.
    pub c2pa: bool,
}

fn find(hay: &[u8], needle: &[u8]) -> bool {
    memchr::memmem::find(hay, needle).is_some()
}

/// Searches the bytes: XMP and C2PA both store the IPTC URL as text.
pub fn detect(src: &[u8]) -> Label {
    let mut l = Label::default();
    for t in AI_TYPES {
        if find(src, format!("digitalsourcetype/{t}").as_bytes()) {
            l.generated = true;
            l.kind = t.to_owned();
            break;
        }
    }
    // JUMBF superbox ("jumb") labelled "c2pa": JPEG APP11, PNG caBX, WebP/HEIF boxes.
    l.c2pa = find(src, b"jumb") && find(src, b"c2pa");
    l
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\'' => out.push_str("&#39;"),
            '"' => out.push_str("&#34;"),
            _ => out.push(c),
        }
    }
    out
}

/// An XMP packet with the digital source type and optional copyright.
pub fn xmp(l: &Label, copyright: &str) -> Vec<u8> {
    let mut b = String::with_capacity(600);
    b.push_str("<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>");
    b.push_str(r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#);
    b.push_str(r#"<rdf:Description rdf:about="" xmlns:Iptc4xmpExt="http://iptc.org/std/Iptc4xmpExt/2008-02-29/" xmlns:dc="http://purl.org/dc/elements/1.1/""#);
    b.push_str(&format!(
        r#" Iptc4xmpExt:DigitalSourceType="{IPTC_VOCAB}{}">"#,
        l.kind
    ));
    if !copyright.is_empty() {
        b.push_str(&format!(
            r#"<dc:rights><rdf:Alt><rdf:li xml:lang="x-default">{}</rdf:li></rdf:Alt></dc:rights>"#,
            escape_html(copyright)
        ));
    }
    b.push_str(r#"</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#);
    b.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_labels() {
        let x = r#"<rdf:Description Iptc4xmpExt:DigitalSourceType="http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia"/>"#;
        let l = detect(format!("\u{ff}junk{x}").as_bytes());
        assert!(
            l.generated && l.kind == "trainedAlgorithmicMedia" && !l.c2pa,
            "{l:?}"
        );
        let l =
            detect(b"....jumb....c2pa....digitalsourcetype/compositeWithTrainedAlgorithmicMedia");
        assert!(
            l.generated && l.kind == "compositeWithTrainedAlgorithmicMedia" && l.c2pa,
            "{l:?}"
        );
        assert!(!detect(b"digitalsourcetype/digitalCapture").generated);
    }

    #[test]
    fn xmp_round_trip() {
        let l = Label {
            generated: true,
            kind: "trainedAlgorithmicMedia".into(),
            c2pa: false,
        };
        let x = String::from_utf8(xmp(&l, "© Ana & Co")).unwrap();
        for want in [
            "digitalsourcetype/trainedAlgorithmicMedia",
            "© Ana &amp; Co",
            "<?xpacket end",
        ] {
            assert!(x.contains(want), "missing {want}: {x}");
        }
        assert!(detect(x.as_bytes()).generated);
    }
}
