//! Agent-facing workflow: an existing web project plus a private connection file.
use crate::{publish_limits as limits, store::secret};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
};

const PACKAGING_WAIT_SECONDS: u64 = 1800;

#[derive(Deserialize)]
struct Connection {
    api_url: String,
    app_id: String,
    token: String,
}
/// Entry-point recipes, with preview/experimental status stated in their labels.
pub fn supported_engines() -> Value {
    json!([{"id":"threejs-vite","label":"Three.js / Vite"},{"id":"web","label":"plain HTML/JavaScript"},{"id":"godot-web","label":"Godot web (preview)"},{"id":"unity-web","label":"Unity Web (experimental)"},{"id":"godot-native","label":"Godot desktop single-player (preview)"}])
}
trait PublicationRequest {
    async fn send_to_infuser(self) -> Result<reqwest::Response>;
}
impl PublicationRequest for reqwest::RequestBuilder {
    async fn send_to_infuser(self) -> Result<reqwest::Response> {
        for attempt in 0..=10 {
            let response = self
                .try_clone()
                .context("publication request cannot be retried")?
                .send()
                .await?;
            let delay = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok());
            if response.status() != reqwest::StatusCode::SERVICE_UNAVAILABLE
                || delay.is_none()
                || attempt == 10
            {
                return Ok(response);
            }
            tokio::time::sleep(std::time::Duration::from_secs(delay.unwrap().min(3))).await;
        }
        unreachable!()
    }
}
async fn response(r: reqwest::Response) -> Result<Value> {
    let status = r.status();
    let value: Value = r
        .json()
        .await
        .context("Infuser returned a non-JSON response")?;
    let code = value["error"]["code"]
        .as_str()
        .or_else(|| value["code"].as_str())
        .map(|c| format!(" ({c})"))
        .unwrap_or_default();
    ensure!(
        status.is_success(),
        "{}{code}: {}",
        status,
        value["error"]["message"]
            .as_str()
            .or_else(|| value["error"].as_str())
            .unwrap_or("request failed")
    );
    Ok(value)
}
fn option(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}
fn has(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}
/// Same budget the server applies to a Content-Length of this size. reqwest sends
/// that length, so the client timeout and the server deadline agree.
fn upload_timeout(bytes: u64) -> std::time::Duration {
    std::time::Duration::from_secs(limits::upload_budget_seconds(bytes))
}
fn http_client(args: &[String], timeout: u64) -> Result<reqwest::Client> {
    let mut client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout))
        .redirect(reqwest::redirect::Policy::none());
    if has(args, "--ca-cert") {
        let path = option(args, "--ca-cert").context("--ca-cert requires a PEM file")?;
        let pem = std::fs::read(path).context("cannot read private CA certificate")?;
        client = client.add_root_certificate(reqwest::Certificate::from_pem(&pem)?);
    }
    Ok(client.build()?)
}

/// Insert the SDK module once, outside comments and inert elements.
///
/// Placement is after the first `<head>`, otherwise after `<html>`, otherwise
/// before the first `<script>`. With none of those, it goes after a leading
/// doctype and any BOM or whitespace. A runnable `<script src>` or inline
/// module import of `sdk_path` is left alone. Publish uses the same check.
fn inject_sdk_script(html: &str, sdk_path: &str) -> String {
    let masked = mask_inert(html, sdk_path);
    if masked.imports_sdk || script_src_present(&masked.bytes, sdk_path) {
        return html.to_owned();
    }
    let script = format!("<script type=\"module\" src=\"{sdk_path}\"></script>");
    let at = find_open_tag(&masked.bytes, "head")
        .map(|tag| tag.end)
        .or_else(|| find_open_tag(&masked.bytes, "html").map(|tag| tag.end))
        .or_else(|| find_open_tag(&masked.bytes, "script").map(|tag| tag.start))
        .unwrap_or_else(|| insertion_fallback(html));
    let mut out = String::with_capacity(html.len() + script.len());
    out.push_str(&html[..at]);
    out.push_str(&script);
    out.push_str(&html[at..]);
    out
}

/// True when runnable markup loads `sdk_path` via a script `src` or an inline
/// module `import` / `import()`. Comments, CDATA, and inert regions do not count.
pub(crate) fn html_has_sdk_script(html: &str, sdk_path: &str) -> bool {
    if sdk_path.is_empty() {
        return false;
    }
    let masked = mask_inert(html, sdk_path);
    masked.imports_sdk || script_src_present(&masked.bytes, sdk_path)
}

struct OpenTag {
    start: usize,
    end: usize,
    name_start: usize,
    name_end: usize,
}

struct Masked {
    bytes: Vec<u8>,
    imports_sdk: bool,
}

enum Seen {
    No,
    Unclosed,
    Tag(OpenTag),
}

/// Space out comments, CDATA, and raw or template contents so a later search
/// cannot see markup that never runs. Indices still match `html`. An unclosed
/// start tag blanks the remainder instead of rescanning it.
fn mask_inert(html: &str, sdk_path: &str) -> Masked {
    let src = html.as_bytes();
    let mut bytes = src.to_vec();
    let mut imports_sdk = false;
    let mut i = 0;
    while i < src.len() {
        if let Some(end) = hidden_region(src, i) {
            blank(&mut bytes, i, end);
            i = end;
            continue;
        }
        match open_tag(src, i) {
            Seen::No => i += 1,
            Seen::Unclosed => {
                blank(&mut bytes, i, src.len());
                break;
            }
            Seen::Tag(tag) => {
                let name = &src[tag.name_start..tag.name_end];
                if name.eq_ignore_ascii_case(b"template") {
                    let end = template_end(src, tag.end);
                    blank(&mut bytes, tag.end, end);
                    i = end;
                } else if let Some(raw) = raw_element(name) {
                    let end = close_tag(src, tag.end, raw).unwrap_or(src.len());
                    if !imports_sdk && raw == b"script" {
                        let module = attr_eq(&src[tag.start..tag.end], b"type", b"module");
                        imports_sdk =
                            body_imports_sdk(&src[tag.end..end], sdk_path.as_bytes(), module);
                    }
                    blank(&mut bytes, tag.end, end);
                    i = end;
                } else {
                    i = tag.end;
                }
            }
        }
    }
    Masked { bytes, imports_sdk }
}

fn blank(bytes: &mut [u8], start: usize, end: usize) {
    for byte in &mut bytes[start..end] {
        *byte = b' ';
    }
}

fn hidden_region(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes[i..].starts_with(b"<!--") {
        return Some(find_seq(bytes, i + 4, b"-->").unwrap_or(bytes.len()));
    }
    if starts_with_ignore_ascii(bytes, i, b"<![cdata[") {
        return Some(find_seq(bytes, i + 9, b"]]>").unwrap_or(bytes.len()));
    }
    None
}

fn raw_element(name: &[u8]) -> Option<&'static [u8]> {
    const RAW: &[&[u8]] = &[b"script", b"style", b"textarea", b"noscript", b"title"];
    RAW.iter()
        .copied()
        .find(|raw| name.eq_ignore_ascii_case(raw))
}

fn template_end(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        if let Some(end) = hidden_region(bytes, i) {
            i = end;
            continue;
        }
        if closing_named(bytes, i, b"template") {
            depth -= 1;
            i = tag_end(bytes, i + 2 + b"template".len()).unwrap_or(bytes.len());
            continue;
        }
        match open_tag(bytes, i) {
            Seen::Unclosed => return bytes.len(),
            Seen::Tag(tag) => {
                let name = &bytes[tag.name_start..tag.name_end];
                i = if name.eq_ignore_ascii_case(b"template") {
                    depth += 1;
                    tag.end
                } else if let Some(raw) = raw_element(name) {
                    close_tag(bytes, tag.end, raw).unwrap_or(bytes.len())
                } else {
                    tag.end
                };
            }
            Seen::No => i += 1,
        }
    }
    i
}

fn close_tag(bytes: &[u8], from: usize, name: &[u8]) -> Option<usize> {
    let mut i = from;
    while i + 2 + name.len() <= bytes.len() {
        if closing_named(bytes, i, name) {
            return tag_end(bytes, i + 2 + name.len());
        }
        i += 1;
    }
    None
}

fn closing_named(bytes: &[u8], i: usize, name: &[u8]) -> bool {
    let end = i + 2 + name.len();
    bytes.get(i) == Some(&b'<')
        && bytes.get(i + 1) == Some(&b'/')
        && bytes
            .get(i + 2..end)
            .is_some_and(|got| got.eq_ignore_ascii_case(name))
        && bytes.get(end).is_some_and(|byte| is_tag_boundary(*byte))
}

fn find_open_tag(bytes: &[u8], name: &str) -> Option<OpenTag> {
    let mut i = 0;
    while i < bytes.len() {
        match open_tag(bytes, i) {
            Seen::Tag(tag)
                if bytes[tag.name_start..tag.name_end].eq_ignore_ascii_case(name.as_bytes()) =>
            {
                return Some(tag);
            }
            Seen::Tag(tag) => i = tag.end,
            Seen::Unclosed => return None,
            Seen::No => i += 1,
        }
    }
    None
}

fn script_src_present(bytes: &[u8], sdk_path: &str) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        match open_tag(bytes, i) {
            Seen::Tag(tag) => {
                if bytes[tag.name_start..tag.name_end].eq_ignore_ascii_case(b"script")
                    && attr_is_sdk(&bytes[tag.start..tag.end], sdk_path)
                {
                    return true;
                }
                i = tag.end;
            }
            Seen::Unclosed => return false,
            Seen::No => i += 1,
        }
    }
    false
}

fn open_tag(bytes: &[u8], i: usize) -> Seen {
    if bytes.get(i) != Some(&b'<') {
        return Seen::No;
    }
    match bytes.get(i + 1) {
        Some(b'/' | b'!' | b'?') | None => return Seen::No,
        Some(_) => {}
    }
    let name_start = i + 1;
    let mut name_end = name_start;
    while bytes
        .get(name_end)
        .is_some_and(|byte| byte.is_ascii_alphanumeric())
    {
        name_end += 1;
    }
    if name_end == name_start
        || !bytes
            .get(name_end)
            .is_some_and(|byte| is_tag_boundary(*byte))
    {
        return Seen::No;
    }
    match tag_end(bytes, name_end) {
        Some(end) => Seen::Tag(OpenTag {
            start: i,
            end,
            name_start,
            name_end,
        }),
        None => Seen::Unclosed,
    }
}

fn attr_is_sdk(tag: &[u8], sdk_path: &str) -> bool {
    attr_value(tag, b"src").is_some_and(|value| src_is_sdk_path(value, sdk_path.as_bytes()))
}

fn attr_eq(tag: &[u8], name: &[u8], expect: &[u8]) -> bool {
    attr_value(tag, name).is_some_and(|value| trim_ascii(value).eq_ignore_ascii_case(expect))
}

fn attr_value<'a>(tag: &'a [u8], want: &[u8]) -> Option<&'a [u8]> {
    let mut i = 1;
    while i < tag.len() && tag[i].is_ascii_alphanumeric() {
        i += 1;
    }
    while i < tag.len() {
        while i < tag.len() && tag[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= tag.len() || matches!(tag[i], b'>' | b'/') {
            break;
        }
        let name_start = i;
        while i < tag.len()
            && !tag[i].is_ascii_whitespace()
            && !matches!(tag[i], b'=' | b'>' | b'/')
        {
            i += 1;
        }
        let name = &tag[name_start..i];
        while i < tag.len() && tag[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= tag.len() || tag[i] != b'=' {
            continue;
        }
        i += 1;
        while i < tag.len() && tag[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < tag.len() && matches!(tag[i], b'"' | b'\'') {
            let quote = tag[i];
            i += 1;
            let start = i;
            while i < tag.len() && tag[i] != quote {
                i += 1;
            }
            let value = &tag[start..i];
            if i < tag.len() {
                i += 1;
            }
            value
        } else {
            let start = i;
            while i < tag.len() && !tag[i].is_ascii_whitespace() && tag[i] != b'>' {
                i += 1;
            }
            &tag[start..i]
        };
        if name.eq_ignore_ascii_case(want) {
            return Some(value);
        }
    }
    None
}

fn src_is_sdk_path(value: &[u8], sdk_path: &[u8]) -> bool {
    let value = trim_ascii(value);
    let rest = if starts_with_ignore_ascii(value, 0, b"https://") {
        &value[8..]
    } else if starts_with_ignore_ascii(value, 0, b"http://") {
        &value[7..]
    } else if value.starts_with(b"//") {
        &value[2..]
    } else {
        value
    };
    let path = if rest.len() != value.len() {
        rest.iter()
            .position(|byte| *byte == b'/')
            .map(|index| &rest[index..])
            .unwrap_or(b"")
    } else {
        rest
    };
    let path = match path.iter().position(|byte| matches!(*byte, b'?' | b'#')) {
        Some(index) => &path[..index],
        None => path,
    };
    let mut path = path;
    while let Some(next) = path.strip_prefix(b"./") {
        path = next;
    }
    let mut flat = Vec::with_capacity(path.len());
    let mut i = 0;
    while i < path.len() {
        if path[i..].starts_with(b"/./") {
            flat.push(b'/');
            i += 3;
        } else {
            flat.push(path[i]);
            i += 1;
        }
    }
    flat.as_slice() == sdk_path
        || sdk_path
            .strip_prefix(b"/")
            .is_some_and(|relative| flat.as_slice() == relative)
}

fn trim_ascii(value: &[u8]) -> &[u8] {
    let Some(start) = value.iter().position(|byte| !byte.is_ascii_whitespace()) else {
        return &value[value.len()..];
    };
    let end = value
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())
        .map(|i| i + 1)
        .unwrap_or(start);
    &value[start..end]
}

fn body_imports_sdk(body: &[u8], sdk_path: &[u8], module: bool) -> bool {
    let mut i = 0;
    while i < body.len() {
        if let Some(end) = js_skip(body, i) {
            i = end;
            continue;
        }
        if let Some((_, next)) = js_string(body, i) {
            i = next;
            continue;
        }
        if !keyword_at(body, i, b"import") {
            i += 1;
            continue;
        }
        let mut j = i + b"import".len();
        while j < body.len() && body[j].is_ascii_whitespace() {
            j += 1;
        }
        if body.get(j) == Some(&b'(') {
            j += 1;
            while j < body.len() && body[j].is_ascii_whitespace() {
                j += 1;
            }
            if js_string(body, j).is_some_and(|(text, _)| src_is_sdk_path(text, sdk_path)) {
                return true;
            }
        } else if module {
            let mut from = false;
            let mut saw_string = false;
            while j < body.len() && body[j] != b';' {
                if let Some(end) = js_skip(body, j) {
                    j = end;
                    continue;
                }
                if keyword_at(body, j, b"from") {
                    from = true;
                    j += 4;
                    continue;
                }
                if let Some((text, next)) = js_string(body, j) {
                    if (from || !saw_string) && src_is_sdk_path(text, sdk_path) {
                        return true;
                    }
                    saw_string = true;
                    j = next;
                    continue;
                }
                j += 1;
            }
        }
        i = j.max(i + 1);
    }
    false
}

fn js_skip(body: &[u8], i: usize) -> Option<usize> {
    if body[i..].starts_with(b"//") {
        return Some(
            body[i..]
                .iter()
                .position(|byte| *byte == b'\n')
                .map(|rel| i + rel + 1)
                .unwrap_or(body.len()),
        );
    }
    if body[i..].starts_with(b"/*") {
        return Some(find_seq(body, i + 2, b"*/").unwrap_or(body.len()));
    }
    None
}

fn js_string(bytes: &[u8], i: usize) -> Option<(&[u8], usize)> {
    let quote = *bytes.get(i)?;
    if !matches!(quote, b'"' | b'\'' | b'`') {
        return None;
    }
    let mut j = i + 1;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j = j.saturating_add(2).min(bytes.len());
            continue;
        }
        if quote == b'`' && bytes.get(j..j + 2) == Some(b"${") {
            return None;
        }
        if bytes[j] == quote {
            return Some((&bytes[i + 1..j], j + 1));
        }
        j += 1;
    }
    Some((&bytes[i + 1..], bytes.len()))
}

fn keyword_at(bytes: &[u8], i: usize, word: &[u8]) -> bool {
    let end = i + word.len();
    let ident = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$');
    bytes.get(i..end) == Some(word)
        && i.checked_sub(1)
            .and_then(|prev| bytes.get(prev))
            .is_none_or(|byte| !ident(*byte))
        && bytes.get(end).is_none_or(|byte| !ident(*byte))
}

fn find_seq(bytes: &[u8], from: usize, seq: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(seq.len())
        .position(|window| window == seq)
        .map(|rel| from + rel + seq.len())
}

fn starts_with_ignore_ascii(bytes: &[u8], at: usize, prefix: &[u8]) -> bool {
    bytes
        .get(at..at + prefix.len())
        .is_some_and(|slice| slice.eq_ignore_ascii_case(prefix))
}

/// Where to insert when the document has no head, html, or script tag.
/// A leading doctype stays first so the page does not drop into quirks mode.
fn insertion_fallback(html: &str) -> usize {
    let bytes = html.as_bytes();
    let mut i = 0;
    loop {
        if bytes[i..].starts_with(b"\xEF\xBB\xBF") {
            i += 3;
            continue;
        }
        if bytes.get(i).is_some_and(|byte| byte.is_ascii_whitespace()) {
            i += 1;
            continue;
        }
        break;
    }
    if starts_with_ignore_ascii(bytes, i, b"<!doctype") {
        let name_end = i + b"<!doctype".len();
        if bytes
            .get(name_end)
            .is_some_and(|byte| is_tag_boundary(*byte))
        {
            if let Some(end) = tag_end(bytes, name_end) {
                return end;
            }
            return bytes.len();
        }
    }
    i
}

fn is_tag_boundary(byte: u8) -> bool {
    matches!(byte, b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

fn tag_end(bytes: &[u8], mut i: usize) -> Option<usize> {
    let mut quote = None;
    while i < bytes.len() {
        let byte = bytes[i];
        if let Some(end) = quote {
            if byte == end {
                quote = None;
            }
        } else if byte == b'"' || byte == b'\'' {
            quote = Some(byte);
        } else if byte == b'>' {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

pub(crate) fn walk(root: &Path, path: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        // A plain-web export can also be the source project. Ship only the
        // delivery image from this reserved directory, never its art masters.
        if path == root.join("infuser-art") && name != "card-hero.webp" {
            continue;
        }
        let kind = entry.file_type()?;
        ensure!(
            !kind.is_symlink(),
            "export contains a symlink: {}",
            entry.path().display()
        );
        if kind.is_dir() {
            walk(root, &entry.path(), out)?;
        } else if kind.is_file() {
            ensure!(
                !name.ends_with(".credentials.json")
                    && !name.ends_with(".secret")
                    && !name.ends_with(".map"),
                "remove secrets/source maps from export: {name}"
            );
            let relative = entry
                .path()
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");
            out.push((relative, entry.path()));
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn plain_web_export_keeps_art_sources_local() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    std::fs::create_dir_all(root.join("infuser-art/source"))?;
    for name in [
        "index.html",
        crate::card_art::PATH,
        "infuser-art/README.md",
        "infuser-art/source/master.png",
    ] {
        std::fs::write(root.join(name), b"fixture")?;
    }
    let mut files = Vec::new();
    walk(root, root, &mut files)?;
    let mut names: Vec<_> = files.into_iter().map(|(name, _)| name).collect();
    names.sort();
    assert_eq!(names, vec!["index.html", crate::card_art::PATH]);
    Ok(())
}

#[cfg(test)]
#[test]
fn sdk_script_injection_covers_head_html_script_and_a_bare_document() {
    let path = "/_infuser/sdk.js";
    let tag = format!("<script type=\"module\" src=\"{path}\"></script>");
    let cases = [
        (
            "<head><title>x</title>",
            format!("<head>{tag}<title>x</title>"),
        ),
        (
            "<head lang=\"en\"><body>",
            format!("<head lang=\"en\">{tag}<body>"),
        ),
        ("<HEAD><body>", format!("<HEAD>{tag}<body>")),
        (
            "<head\n lang=\"en\"><body>",
            format!("<head\n lang=\"en\">{tag}<body>"),
        ),
        ("<html><head><body>", format!("<html><head>{tag}<body>")),
        (
            "<html lang=\"en\"><body>",
            format!("<html lang=\"en\">{tag}<body>"),
        ),
        ("<HTML><body>", format!("<HTML>{tag}<body>")),
        (
            "<script src=\"game.js\"></script>",
            format!("{tag}<script src=\"game.js\"></script>"),
        ),
        (
            "<header>Title</header><script src=\"a.js\"></script>",
            format!("<header>Title</header>{tag}<script src=\"a.js\"></script>"),
        ),
        ("<p>Play</p>", format!("{tag}<p>Play</p>")),
        (
            "<head data-x=\"a>b\"><body>",
            format!("<head data-x=\"a>b\">{tag}<body>"),
        ),
        (
            "<!-- <head> --><script src=\"a.js\"></script>",
            format!("<!-- <head> -->{tag}<script src=\"a.js\"></script>"),
        ),
        (
            "<!-- <head> --><head><body>",
            format!("<!-- <head> --><head>{tag}<body>"),
        ),
        (
            "<script>const t=\"<head>\";</script><head>",
            format!("<script>const t=\"<head>\";</script><head>{tag}"),
        ),
        (
            "<SCRIPT>const t=\"<HEAD>\";</SCRIPT><HEAD>",
            format!("<SCRIPT>const t=\"<HEAD>\";</SCRIPT><HEAD>{tag}"),
        ),
        (
            "<template><head></head></template><body>",
            format!("{tag}<template><head></head></template><body>"),
        ),
        (
            "<template><template><head></template></template><head>",
            format!("<template><template><head></template></template><head>{tag}"),
        ),
        (
            "<template><script>const t=\"</template>\";</script><head></template><p>",
            format!("{tag}<template><script>const t=\"</template>\";</script><head></template><p>"),
        ),
        (
            "<textarea><head></textarea><head>",
            format!("<textarea><head></textarea><head>{tag}"),
        ),
        (
            "<noscript><head></noscript><head>",
            format!("<noscript><head></noscript><head>{tag}"),
        ),
        (
            "<style><head></style><head>",
            format!("<style><head></style><head>{tag}"),
        ),
        (
            "<title><head></title><head>",
            format!("<title><head></title><head>{tag}"),
        ),
        (
            "<svg><![CDATA[<head>]]></svg><head>",
            format!("<svg><![CDATA[<head>]]></svg><head>{tag}"),
        ),
        (
            "<![cdata[<head>]]><head>",
            format!("<![cdata[<head>]]><head>{tag}"),
        ),
        ("<!-- <head>", format!("{tag}<!-- <head>")),
        (
            "<div title=\"<head>\"></div><head><body>",
            format!("<div title=\"<head>\"></div><head>{tag}<body>"),
        ),
        (
            "<!DOCTYPE html><p>Play</p>",
            format!("<!DOCTYPE html>{tag}<p>Play</p>"),
        ),
        (
            "\u{feff}<!doctype html><p>",
            format!("\u{feff}<!doctype html>{tag}<p>"),
        ),
        (
            " \n<!DoCtYpE html>\n<p>",
            format!(" \n<!DoCtYpE html>{tag}\n<p>"),
        ),
        ("\u{feff}<p>Play</p>", format!("\u{feff}{tag}<p>Play</p>")),
    ];
    for (html, expected) in cases {
        let injected = inject_sdk_script(html, path);
        assert_eq!(injected, expected, "{html}");
        assert_eq!(injected.matches(&tag).count(), 1, "{html}");
    }
    let present = format!("{tag}<p>Play</p>");
    assert_eq!(inject_sdk_script(&present, path), present);
    let once = inject_sdk_script("<p>Play</p>", path);
    assert_eq!(inject_sdk_script(&once, path), once);
}

#[cfg(test)]
#[test]
fn sdk_script_detection_requires_a_real_src() {
    let path = "/_infuser/sdk.js";
    let tag = format!("<script type=\"module\" src=\"{path}\"></script>");
    let present = [
        format!("<script type=\"module\" src=\"{path}\"></script><p>"),
        format!("<SCRIPT SRC='{path}'></SCRIPT>"),
        format!("<script src = \"{path}\"></script>"),
        format!("<script src={path}></script>"),
        format!("<script src=\"{path}?v=1\"></script>"),
        format!("<script src=\"{path}#game\"></script>"),
        format!("<head>{tag}</head>"),
        "<script src=\"/_infuser/sdk/v1.js\"></script>".to_owned(),
        format!("<script type=\"module\">import \"{path}\";</script>"),
        format!("<script type=\"module\">import sdk from \"{path}\";</script>"),
        format!("<script type=\"module\">import(\"{path}\")</script>"),
        format!("<script>import(\"{path}\")</script>"),
        format!("<script type=\"module\">import \".{path}\";</script>"),
        format!("<script src=\"https://play.example{path}\"></script>"),
        format!("<script src=\"HTTPS://play.example{path}?v=1\"></script>"),
        format!("<script src=\".{path}\"></script>"),
        "<script src=\"/_infuser/./sdk.js\"></script>".to_owned(),
        format!("<script @click=\"go\" src=\"{path}\"></script>"),
        format!("<script src=\"{path}\" @click></script>"),
    ];
    for html in &present {
        let sdk = if html.contains("v1.js") {
            "/_infuser/sdk/v1.js"
        } else {
            path
        };
        assert!(html_has_sdk_script(html, sdk), "{html}");
        assert_eq!(inject_sdk_script(html, sdk), *html);
    }
    let absent = [
        format!("<!-- {path} -->"),
        format!("<!-- <script src=\"{path}\"></script> -->"),
        format!("<script src=\"{path}.map\"></script>"),
        format!("<script src=\"{path}/extra\"></script>"),
        format!("<p>{path}</p>"),
        format!("<template><script src=\"{path}\"></script></template>"),
        format!("<textarea><script src=\"{path}\"></script></textarea>"),
        format!("<noscript><script src=\"{path}\"></script></noscript>"),
        format!("<script>const t=\"{path}\";</script>"),
        format!("<!-- <script src=\"{path}\"></script>"),
        format!("<style>/* {path} */</style>"),
        format!("<title>{path}</title>"),
        format!("<link href=\"{path}\">"),
        "<script src=\"/_infuser/sdk/v1.js.map\"></script>".to_owned(),
        format!("<script>import \"{path}\";</script>"),
        format!("<script type=\"module\">// import \"{path}\"</script>"),
        format!("<script type=\"module\">const s = \"{path}\";</script>"),
        format!("<template><script type=\"module\">import \"{path}\";</script></template>"),
        format!("<script src=\"https://play.example{path}.map\"></script>"),
        format!("<script src=\"https://play.example/games{path}\"></script>"),
    ];
    for html in &absent {
        let sdk = if html.contains("v1.js") {
            "/_infuser/sdk/v1.js"
        } else {
            path
        };
        assert!(!html_has_sdk_script(html, sdk), "{html}");
        let injected = inject_sdk_script(html, sdk);
        let inserted = format!("<script type=\"module\" src=\"{sdk}\"></script>");
        assert_eq!(
            injected.matches(&inserted).count(),
            1,
            "{html} -> {injected}"
        );
    }
}

#[cfg(test)]
#[test]
fn unclosed_tag_scan_stays_linear() {
    let path = "/_infuser/sdk.js";
    let tag = format!("<script type=\"module\" src=\"{path}\"></script>");
    // 240 KB of an unclosed `<head ` used to rescan from every byte.
    let html = "<head ".repeat(40_000);
    assert!(html.len() >= 240_000);
    let started = std::time::Instant::now();
    let injected = inject_sdk_script(&html, path);
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "unclosed scan took {elapsed:?}"
    );
    assert_eq!(injected, format!("{tag}{html}"));

    let mut late = "<p>".repeat(20_000);
    late.push_str("<head><body>");
    let started = std::time::Instant::now();
    let injected = inject_sdk_script(&late, path);
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "closed-tag scan took {elapsed:?}"
    );
    assert!(
        injected.contains(&format!("<head>{tag}<body>")),
        "{injected}"
    );
}

pub async fn run(args: &[String]) -> Result<()> {
    let connection_path=args.get(1).context("usage: infuser publish CONNECTION.credentials.json PROJECT [--solo] [--preview] [--beta] [--allow-duplicate-title] [--title TITLE] [--web-dir EXPORT] [--native-linux EXPORT] [--native-windows EXPORT] [--native-only]")?;
    let connection: Connection = serde_json::from_slice(&std::fs::read(connection_path)?)?;
    let url = reqwest::Url::parse(&connection.api_url)?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "connection requires an HTTPS API URL"
    );
    ensure!(
        crate::config::slug(&connection.app_id),
        "invalid app ID in connection file"
    );
    let api = connection.api_url.trim_end_matches('/');
    // File PUTs override this. Publish stays here: that call waits while the
    // server precompresses files of 64 MiB and under.
    let http = http_client(args, limits::REQUEST_SECONDS)?;
    if args[0] == "unpublish" {
        response(
            http.delete(format!("{api}/api/publisher/apps/{}", connection.app_id))
                .bearer_auth(&connection.token)
                .send_to_infuser()
                .await?,
        )
        .await?;
        println!("Game removed from the library. Builds and saves are retained.");
        return Ok(());
    }
    let project = Path::new(
        args.get(2)
            .context("project or exported web folder required")?,
    )
    .canonicalize()?;
    let config_path = project.join("infuser.game.json");
    let settings: Value = if config_path.exists() {
        serde_json::from_slice(&std::fs::read(config_path)?)?
    } else {
        json!({})
    };
    let package: Value = std::fs::read(project.join("package.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(json!({}));
    let engine = if project.join("project.godot").exists() {
        "godot"
    } else if project.join("ProjectSettings/ProjectVersion.txt").is_file()
        || project.join("Assets").is_dir() && project.join("ProjectSettings").is_dir()
    {
        "unity"
    } else if package["devDependencies"]["vite"].is_string()
        || package["dependencies"]["vite"].is_string()
    {
        "vite"
    } else {
        "web"
    };
    let title = option(args, "--title")
        .or_else(|| settings["title"].as_str().map(str::to_owned))
        .unwrap_or_else(|| {
            connection
                .app_id
                .split('-')
                .map(|s| {
                    let mut c = s.chars();
                    c.next()
                        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
                .join(" ")
        });
    let modes = if has(args, "--solo") {
        json!(["solo"])
    } else {
        settings.get("play_modes").cloned().context("Declare --solo, or put play_modes and multiplayer settings in infuser.game.json. Infuser never guesses multiplayer topology.")?
    };
    let solo = modes.as_array().is_some_and(|a| a.contains(&json!("solo")));
    let mut manifest = json!({"schema_version":1,"app_id":connection.app_id,"title":title,"tags":settings.get("tags").cloned().unwrap_or(json!([])),"play_modes":modes,"solo_runtime":if solo{settings.get("solo_runtime").cloned().unwrap_or(json!("client_only"))}else{Value::Null},"multiplayer":settings.get("multiplayer").cloned().unwrap_or(Value::Null)});
    if let Some(saves) = settings.get("cloud_saves") {
        manifest["cloud_saves"] = saves.clone();
    }
    if let Some(start) = settings.get("server_start") {
        manifest["server_start"] = start.clone();
    }
    if let Some(intents) = settings.get("launch_intents") {
        manifest["launch_intents"] = intents.clone();
    }
    if let Some(sdk) = settings.get("sdk") {
        manifest["sdk"] = sdk.clone();
    }
    for field in ["sessions", "server_connection", "orientation", "resolution"] {
        if let Some(value) = settings.get(field) {
            manifest[field] = value.clone();
        }
    }
    let parsed: crate::manifest::Manifest = serde_json::from_value(manifest.clone())?;
    parsed.validate()?;
    let mut server = settings.get("server").cloned().unwrap_or(Value::Null);
    let mut server_source = None;
    let mut recipe = None;
    if server.get("runtime").is_some() {
        let dir = server
            .get("dir")
            .and_then(Value::as_str)
            .context("managed server needs dir pointing at its source folder")?
            .to_owned();
        server
            .as_object_mut()
            .context("server must be an object")?
            .remove("dir");
        let declaration: crate::server_package::Recipe = serde_json::from_value(server)?;
        let source = project
            .join(dir)
            .canonicalize()
            .context("server source directory does not exist")?;
        ensure!(
            source.is_dir() && source.starts_with(&project),
            "server dir must be inside this project"
        );
        recipe = Some(declaration);
        server_source = Some(source);
        server = Value::Null;
    }
    let capabilities = response(
        http.get(format!("{api}/api/publisher/capabilities"))
            .bearer_auth(&connection.token)
            .send_to_infuser()
            .await?,
    )
    .await?;
    if capabilities["game_metadata"]["orientations"]
        .as_array()
        .is_some_and(|values| values.contains(&json!(parsed.orientation)))
    {
        manifest["orientation"] = json!(parsed.orientation);
    } else {
        ensure!(
            parsed.orientation == crate::manifest::Orientation::Landscape,
            "This Infuser server does not advertise portrait orientation support."
        );
        manifest.as_object_mut().unwrap().remove("orientation");
    }
    if parsed.resolution != crate::manifest::Resolution::Hd {
        if capabilities["game_metadata"]["resolutions"]
            .as_array()
            .is_some_and(|values| values.contains(&json!(parsed.resolution)))
        {
            manifest["resolution"] = json!(parsed.resolution);
        } else {
            manifest.as_object_mut().unwrap().remove("resolution");
        }
    } else {
        manifest.as_object_mut().unwrap().remove("resolution");
    }
    if let Some(recipe) = &recipe {
        let packaging = &capabilities["server_packaging"];
        ensure!(
            packaging["version"] == 1 && packaging["enabled"] == true,
            "this Infuser has not enabled managed server packaging yet"
        );
        ensure!(
            packaging["recipes"]
                .as_array()
                .is_some_and(
                    |recipes| recipes.iter().any(|r| r["runtime"] == recipe.runtime
                        && r["node_majors"]
                            .as_array()
                            .is_some_and(|versions| versions.contains(&json!(recipe.node_major))))
                ),
            "requested Node recipe/version is unavailable on this Infuser"
        );
    }
    if let Some(sdk) = &parsed.sdk {
        sdk.admit(&capabilities["sdk"])?;
    }
    if let Some(saves) = &parsed.cloud_saves {
        ensure!(
            capabilities["cloud_checkpoints"]["version"] == 1,
            "this Infuser does not support declared cloud checkpoints yet"
        );
        for file in saves.groups.iter().flat_map(|group| &group.files) {
            ensure!(
                capabilities["cloud_checkpoints"]["formats"]
                    .as_array()
                    .is_some_and(|formats| formats.iter().any(|format| format == &file.format)),
                "this Infuser does not support cloud save format {}",
                file.format
            );
        }
    }
    if parsed.server_start.is_some() {
        ensure!(
            capabilities["runtime_sessions"]["version"] == 1,
            "this Infuser does not support on-demand server sessions yet"
        );
    }
    if let Some(m) = &parsed.multiplayer {
        if !parsed.launch_intents.is_empty() {
            ensure!(
                capabilities["launch_intents"]["version"] == 1,
                "this Infuser does not support Join friend launch intents yet"
            );
        }
        let mode = serde_json::to_value(&m.mode)?;
        ensure!(
            capabilities["multiplayer"][mode.as_str().unwrap()] == true,
            "this Infuser cannot host {} yet",
            mode
        );
    }
    println!("Detected {engine}. Preparing {title}…");
    let override_dir =
        option(args, "--web-dir").or_else(|| settings["web_dir"].as_str().map(str::to_owned));
    let native_only = has(args, "--native-only")
        || settings
            .get("native_only")
            .map(|v| v.as_bool().context("native_only must be a boolean"))
            .transpose()?
            .unwrap_or(false);
    let mut native_dirs = Vec::new();
    for (platform, flag, setting) in [
        ("linux-x86_64", "--native-linux", "native_linux"),
        ("windows-x86_64", "--native-windows", "native_windows"),
    ] {
        let path = if has(args, flag) {
            option(args, flag).with_context(|| format!("{flag} requires an export directory"))?
        } else if let Some(value) = settings.get(setting) {
            value
                .as_str()
                .with_context(|| format!("{setting} must be an export directory path"))?
                .to_owned()
        } else {
            continue;
        };
        ensure!(
            !path.trim().is_empty(),
            "{setting} requires an export directory path"
        );
        let dir = project.join(path);
        let mut entries = std::fs::read_dir(&dir).with_context(|| {
            format!("Cannot open {setting} export directory '{}'", dir.display())
        })?;
        ensure!(
            entries.next().transpose()?.is_some(),
            "{setting} export directory '{}' is empty",
            dir.display()
        );
        native_dirs.push((platform.to_owned(), dir));
    }
    ensure!(
        !native_only || !native_dirs.is_empty(),
        "native_only / --native-only requires a native export directory"
    );
    if !native_dirs.is_empty() {
        ensure!(
            engine == "godot",
            "native preview currently supports Godot exports"
        );
        ensure!(
            capabilities["native_delivery"]["version"] == 1,
            "this server needs native delivery support first"
        );
        ensure!(
            parsed.multiplayer.is_none()
                && matches!(
                    parsed.solo_runtime,
                    Some(crate::manifest::SoloRuntime::ClientOnly)
                ),
            "native preview supports client-only single-player games; keep multiplayer in the tested web export for now"
        );
    }
    let native = if native_dirs.is_empty() {
        None
    } else {
        Some(crate::native::pack(&native_dirs, native_only)?)
    };
    let native_web = tempfile::tempdir()?;
    let mut godot_export = None;
    let export = if native_only {
        std::fs::write(
            native_web.path().join("index.html"),
            "<!doctype html><title>Infuser Play game</title><p>Open this game in Infuser Play from your Infuser Library.</p>",
        )?;
        native_web.path().to_path_buf()
    } else if let Some(dir) = override_dir {
        project.join(dir)
    } else if engine == "unity" {
        anyhow::bail!(
            "Unity project detected. Export Web using your existing Unity Editor, then publish with --web-dir <export-folder> (or set web_dir in infuser.game.json). Choose the folder containing index.html and Build/. Infuser does not upload Unity source projects or install an Editor."
        );
    } else if engine == "vite" {
        ensure!(
            project.join("node_modules").exists(),
            "Run npm ci (or the project's package manager install) first, then publish again."
        );
        let status = tokio::process::Command::new("npm")
            .args(["run", "build"])
            .current_dir(&project)
            .stdin(Stdio::null())
            .status()
            .await
            .context("npm is needed on the game-making machine, not the Infuser server")?;
        ensure!(status.success(), "Vite build failed");
        project.join("dist")
    } else if engine == "godot" {
        let presets=std::fs::read_to_string(project.join("export_presets.cfg")).context("Add a Godot Web export preset, then publish again. The game-making agent can create it; no server/container configuration is needed.")?;
        let mut name = String::new();
        let mut web = None;
        for line in presets.lines() {
            if line.starts_with("[preset.") {
                name.clear();
            }
            if let Some(n) = line.strip_prefix("name=\"") {
                name = n.trim_end_matches('"').into();
            }
            if line == "platform=\"Web\"" {
                web = Some(name.clone());
                break;
            }
        }
        let preset = web
            .filter(|n| !n.is_empty())
            .context("No Web export preset found")?;
        let dir = tempfile::Builder::new()
            .prefix("infuser-export-")
            .tempdir()?;
        let export = dir.path().to_path_buf();
        godot_export = Some(dir);
        let binary = option(args, "--godot").unwrap_or_else(|| "godot".into());
        let status=tokio::process::Command::new(binary).args(["--headless","--path"]).arg(&project).args(["--export-release",&preset]).arg(export.join("index.html")).stdin(Stdio::null()).status().await.context("Install Godot with matching export templates, or use --web-dir with an existing export")?;
        ensure!(status.success(), "Godot Web export failed");
        export
    } else {
        project.clone()
    };
    let export = export.canonicalize().with_context(|| {
        format!(
            "Cannot open web export directory '{}'. Relative --web-dir paths are resolved from project '{}'; choose the built folder containing index.html.",
            export.display(), project.display()
        )
    })?;
    ensure!(
        export.join("index.html").is_file(),
        "Web export entry file not found: '{}'. Set --web-dir to the built folder containing index.html.",
        export.join("index.html").display()
    );
    ensure!(
        engine != "unity"
            || (!export.join("ProjectSettings").is_dir() && !export.join("Library").is_dir()),
        "This looks like a Unity source project, not a Web export: '{}'. Set --web-dir to the built folder containing index.html and Build/; do not publish Assets, ProjectSettings or Library.",
        export.display()
    );
    let unity_package = project.join("Packages/manifest.json");
    let unity_adapter = engine == "unity"
        && (project.join("Assets/Infuser").is_dir()
            || (unity_package.is_file()
                && serde_json::from_slice::<serde_json::Value>(&std::fs::read(&unity_package)?)
                    .context("Cannot parse Unity Packages/manifest.json")?
                    .get("dependencies")
                    .and_then(|dependencies| dependencies.get("org.infuser.unity-web"))
                    .is_some()));
    ensure!(
        engine != "unity" || !unity_adapter || export.join("infuser-unity.mjs").is_file(),
        "Unity adapter found, but the export is missing '{}'. Rebuild Web with the complete Infuser adapter and its Editor hook before publishing.",
        export.join("infuser-unity.mjs").display()
    );
    // Upload the export only. The project, node_modules and credentials never leave this machine.
    let mut files = Vec::new();
    walk(&export, &export, &mut files)?;
    let mut server_files = Vec::new();
    if let Some(source) = &server_source {
        let web = export.canonicalize()?;
        ensure!(
            &web != source,
            "web export and server source must be separate directories; set web_dir to the public client export"
        );
        files.retain(|(_, path)| !path.starts_with(source));
        walk(source, source, &mut server_files)?;
        server_files.retain(|(_, path)| !path.starts_with(&web));
        ensure!(
            server_files.len() <= limits::FILE_COUNT,
            "too many server source files"
        );
        let mut server_bytes = 0;
        for (name, path) in &server_files {
            ensure!(
                crate::server_package::source_path(name),
                "exclude unsupported file from server source: {name}"
            );
            let size = path.metadata()?.len();
            ensure!(
                size <= crate::server_package::SOURCE_FILE_BYTES as u64,
                "server source file exceeds {} MiB: {name}",
                crate::server_package::SOURCE_FILE_BYTES as u64 / limits::MIB
            );
            server_bytes += size;
        }
        ensure!(
            server_bytes <= crate::server_package::SOURCE_BYTES,
            "server source exceeds {} MiB",
            crate::server_package::SOURCE_BYTES / limits::MIB
        );
        let recipe = recipe.as_ref().unwrap();
        ensure!(
            server_files.iter().any(|(name, _)| name == &recipe.entry),
            "server entry file is missing from its source folder"
        );
        crate::server_package::dependencies(
            &std::fs::read(source.join("package.json"))?,
            &std::fs::read(source.join("package-lock.json"))?,
        )?;
        server_files.sort_by(|a, b| a.0.cmp(&b.0));
    }
    if let Some(native) = &native {
        files.retain(|(name, _)| !name.starts_with("infuser-native/"));
        walk(native.path(), native.path(), &mut files)?;
    }
    // Godot packages resources inside a PCK. Attach only this conventional
    // delivery image separately; never upload the art master or provenance files.
    let hero = project.join(crate::card_art::PATH);
    if !files.iter().any(|(name, _)| name == crate::card_art::PATH) && hero.exists() {
        ensure!(
            !project
                .join("infuser-art")
                .symlink_metadata()?
                .file_type()
                .is_symlink()
                && hero.symlink_metadata()?.file_type().is_file(),
            "card hero must be a regular project file"
        );
        files.push((crate::card_art::PATH.into(), hero));
    }
    if let Some((_, path)) = files.iter().find(|(name, _)| name == crate::card_art::PATH) {
        ensure!(
            path.metadata()?.len() <= crate::card_art::MAX_BYTES as u64,
            "card hero exceeds 250 KiB"
        );
        crate::card_art::validate(&std::fs::read(path)?)?;
        ensure!(
            capabilities["card_art"]["path"] == crate::card_art::PATH,
            "this Infuser server needs an update before it can accept card artwork"
        );
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    ensure!(files.len() <= limits::FILE_COUNT, "too many exported files");
    // Use the limits this server already advertised. A higher operator limit
    // must be accepted; a lower one fails here, naming the file, before upload.
    let max_file = capabilities["max_file_bytes"]
        .as_u64()
        .unwrap_or(limits::FILE_BYTES);
    let max_build = capabilities["max_build_bytes"]
        .as_u64()
        .unwrap_or(limits::BUILD_BYTES);
    let mut total = 0u64;
    let mut largest: Option<(String, u64)> = None;
    for (name, path) in &files {
        let size = path.metadata()?.len();
        ensure!(
            size <= max_file,
            "{name} is {size} bytes, over this server's per-file limit of {max_file} bytes (max_file_bytes). Nothing was uploaded."
        );
        let bigger = match &largest {
            None => true,
            Some((_, biggest)) => size > *biggest,
        };
        if bigger {
            largest = Some((name.clone(), size));
        }
        total = total.saturating_add(size);
    }
    ensure!(
        total <= max_build,
        "this export is {total} bytes, over this server's build limit of {max_build} bytes (max_build_bytes). Largest file: {}. Nothing was uploaded.",
        largest
            .as_ref()
            .map(|(name, _)| name.as_str())
            .unwrap_or("none")
    );
    let build = format!("b-{}-{}", crate::controller::now(), &secret()[..8]);
    let build_url = format!(
        "{api}/api/publisher/apps/{}/builds/{build}",
        connection.app_id
    );
    let isolated = settings["cross_origin_isolation"]
        .as_bool()
        .unwrap_or(engine == "godot" || files.iter().any(|(n, _)| n.ends_with(".pck")));
    let mut body = json!({"manifest":manifest,"server":server,"spa":settings["spa"].as_bool().unwrap_or(engine=="vite"),"cross_origin_isolation":isolated});
    if let Some(recipe) = &recipe {
        body["server_recipe"] = serde_json::to_value(recipe)?;
    }
    response(
        http.put(&build_url)
            .bearer_auth(&connection.token)
            .json(&body)
            .send_to_infuser()
            .await?,
    )
    .await?;
    println!(
        "Uploading {} files ({:.1} MiB)…",
        files.len(),
        total as f64 / 1048576.
    );
    for (name, path) in files {
        let mut bytes = std::fs::read(path)?;
        if name == "index.html" {
            let mut html = String::from_utf8(bytes).context("index.html must be UTF-8")?;
            let sdk_path = crate::sdk_contract::script(&parsed);
            ensure!(
                !(parsed.sdk.is_some() && html_has_sdk_script(&html, "/_infuser/sdk.js")),
                "Remove the legacy SDK script from index.html when opting into a versioned SDK; use {sdk_path}"
            );
            html = inject_sdk_script(&html, sdk_path);
            bytes = html.into_bytes();
        }
        let mut url = reqwest::Url::parse(&format!("{build_url}/files/"))?;
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("invalid upload URL"))?
            .pop_if_empty()
            .extend(name.split('/'));
        response(
            http.put(url)
                .bearer_auth(&connection.token)
                .timeout(upload_timeout(bytes.len() as u64))
                .header("content-type", "application/octet-stream")
                .body(bytes)
                .send_to_infuser()
                .await?,
        )
        .await
        .with_context(|| format!("upload {name}"))?;
    }
    if recipe.is_some() {
        println!("Uploading {} server source files…", server_files.len());
        for (name, path) in server_files {
            let mut url = reqwest::Url::parse(&format!("{build_url}/server/files/"))?;
            url.path_segments_mut()
                .map_err(|_| anyhow::anyhow!("invalid server upload URL"))?
                .pop_if_empty()
                .extend(name.split('/'));
            let bytes = std::fs::read(path)?;
            response(
                http.put(url)
                    .bearer_auth(&connection.token)
                    .timeout(upload_timeout(bytes.len() as u64))
                    .header("content-type", "application/octet-stream")
                    .body(bytes)
                    .send_to_infuser()
                    .await?,
            )
            .await
            .with_context(|| format!("upload server/{name}"))?;
        }
        let job_url = format!("{build_url}/server-build");
        let mut job = response(
            http.post(&job_url)
                .bearer_auth(&connection.token)
                .send_to_infuser()
                .await?,
        )
        .await?;
        println!("Server packaging queued. Build: {build}");
        let deadline =
            tokio::time::Instant::now() + std::time::Duration::from_secs(PACKAGING_WAIT_SECONDS);
        let mut last_state = String::new();
        loop {
            let state = job["state"]
                .as_str()
                .context("server-build response missing state")?;
            if state != last_state {
                println!("Server: {state}");
                last_state = state.to_owned();
            }
            if state == "ready" {
                break;
            }
            ensure!(
                state != "failed",
                "server packaging failed for {build}: {}\n{}",
                job["error"].as_str().unwrap_or("unknown error"),
                job["logs"].as_str().unwrap_or("")
            );
            ensure!(
                tokio::time::Instant::now() < deadline,
                "server packaging is still pending; inspect {job_url} with the same credentials, then publish this build when ready. The current game is unchanged."
            );
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            job = response(
                http.get(&job_url)
                    .bearer_auth(&connection.token)
                    .send_to_infuser()
                    .await?,
            )
            .await?;
        }
    }
    ensure!(
        !(has(args, "--beta") && has(args, "--preview")),
        "--beta keeps the game for the uploading member; --preview hides it for admins. Use only one."
    );
    let mut publication = json!({"listed":!has(args,"--preview"),"allow_duplicate_title":has(args,"--allow-duplicate-title")});
    if has(args, "--beta") {
        publication["beta"] = json!(true);
    }
    let promotion = response(
        http.post(format!("{build_url}/publish"))
            .bearer_auth(&connection.token)
            .json(&publication)
            .send_to_infuser()
            .await?,
    )
    .await?;
    drop(godot_export);
    if promotion["state"] == "queued" {
        println!(
            "Uploaded {title} ({build}). Update queued; it will activate automatically after the shared session ends and its server sleeps."
        );
    } else if promotion["state"] == "beta" {
        println!(
            "Uploaded {title} ({build}). Unpublished beta: only you can see and play it. Publish this build again without --beta when you want everyone to play it."
        );
    } else {
        println!(
            "Published {title} ({build}). {}",
            if has(args, "--preview") {
                "Admin-only preview: hidden from players."
            } else {
                "Ready in the Library."
            }
        );
    }
    if let Some(url) = promotion["url"].as_str() {
        println!("Game link: {url}");
    }
    Ok(())
}

/// Read a three-hour opaque setup code from stdin; write the durable credential privately.
pub async fn connect(args: &[String]) -> Result<()> {
    use std::io::Read;
    let mut code = String::new();
    std::io::stdin().take(16384).read_to_string(&mut code)?;
    let token = code
        .trim()
        .strip_prefix("infuser_setup_")
        .context("expected the setup code from the Infuser prompt on stdin")?;
    ensure!(
        token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid setup code"
    );
    let app = option(args, "--app").context("--app APP_ID is required")?;
    ensure!(crate::config::slug(&app), "invalid app ID");
    let api_url = option(args, "--server").context("--server HTTPS_ORIGIN is required")?;
    let api_url = api_url.trim_end_matches('/');
    let url = reqwest::Url::parse(api_url)?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/",
        "setup requires an HTTPS API origin"
    );
    let output = PathBuf::from(
        option(args, "--output").unwrap_or_else(|| format!(".local/{app}.credentials.json")),
    );
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    // Reserve the destination before consuming the one-time token. Never overwrite
    // an existing working connection file just because another prompt was pasted.
    let file = crate::private_file::reserve(&output).context(
        "cannot create credential file; choose a new path or reuse the existing connection",
    )?;
    let http = http_client(args, 30)?;
    let connection = response(
        http.post(format!("{}/api/publisher/claim", api_url))
            .json(&json!({"token":token,"app_id":app}))
            .send_to_infuser()
            .await?,
    )
    .await?;
    ensure!(
        connection["app_id"] == app
            && connection["api_url"] == api_url
            && connection["token"].as_str().is_some_and(|t| t.len() >= 32),
        "server returned an unexpected connection"
    );
    crate::private_file::finish_json(file, &connection)?;
    println!(
        "Game connected. Credentials saved to {}. Keep this file out of Git and game exports.",
        output.display()
    );
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn publishing_retries_admission_busy_and_preserves_structured_errors() -> Result<()> {
    use axum::{Router, response::IntoResponse, routing::put};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/", listener.local_addr()?);
    let app=Router::new().route("/",put(move |body:String| {let counter=counter.clone();async move {
        assert_eq!(body,"same upload");
        if counter.fetch_add(1,Ordering::Relaxed)==0 {
            (axum::http::StatusCode::SERVICE_UNAVAILABLE,[("retry-after","0")],"busy").into_response()
        } else {
            (axum::http::StatusCode::UNPROCESSABLE_ENTITY,axum::Json(json!({"error":{"code":"fixture_rejected","message":"Missing game entry file"}}))).into_response()
        }
    }}));
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let result = response(
        reqwest::Client::new()
            .put(url)
            .body("same upload")
            .send_to_infuser()
            .await?,
    )
    .await;
    server.abort();
    let message = result.unwrap_err().to_string();
    assert!(
        message.contains("422")
            && message.contains("fixture_rejected")
            && message.contains("Missing game entry file")
    );
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    Ok(())
}
