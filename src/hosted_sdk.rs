//! Insert the SDK module into a hosted build's `index.html` while it is served.
//!
//! The stored file stays the engine export. A page that already has a script
//! whose `src` is exactly the manifest's SDK path is returned unchanged.

use anyhow::Result;
use lol_html::{HtmlRewriter, Settings, element, end_tag, html_content::ContentType};
use sha2::{Digest, Sha256};
use std::{cell::Cell, rc::Rc};

pub(crate) fn inject(html: &[u8], sdk_path: &str) -> Result<Vec<u8>> {
    let found = scan(html, sdk_path)?;
    if found.exact {
        return Ok(html.to_vec());
    }
    let script = format!(r#"<script type="module" src="{sdk_path}"></script>"#);
    let mut output = Vec::with_capacity(html.len() + script.len());
    let injected = Rc::new(Cell::new(false));
    let depth = Rc::new(Cell::new(0u32));
    let mut handlers = vec![template_depth(depth.clone())];
    if found.head {
        let injected = injected.clone();
        let depth = depth.clone();
        let script = script.clone();
        handlers.push(element!("head", move |el| {
            if depth.get() == 0 && !injected.replace(true) {
                el.prepend(&script, ContentType::Html);
            }
            Ok(())
        }));
    } else {
        let injected = injected.clone();
        let script = script.clone();
        handlers.push(element!("*", move |el| {
            if !injected.replace(true) {
                el.before(&script, ContentType::Html);
            }
            Ok(())
        }));
    }
    rewrite(html, handlers, |chunk| output.extend_from_slice(chunk))?;
    if !injected.get() {
        let mut with_script = script.into_bytes();
        with_script.append(&mut output);
        output = with_script;
    }
    Ok(output)
}

/// Strong validator for the bytes actually sent. It changes when the injected
/// SDK path changes, and it is not the file's mtime.
pub(crate) fn etag(body: &[u8]) -> String {
    let digest = Sha256::digest(body);
    let mut tag = String::with_capacity(2 + digest.len() * 2);
    tag.push('"');
    for byte in digest {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        tag.push(char::from(HEX[(byte >> 4) as usize]));
        tag.push(char::from(HEX[(byte & 0xf) as usize]));
    }
    tag.push('"');
    tag
}

pub(crate) fn etag_matches(if_none_match: &str, etag: &str) -> bool {
    if_none_match.split(',').any(|part| {
        let part = part.trim();
        let part = part.strip_prefix("W/").unwrap_or(part).trim();
        part == etag
    })
}

struct Found {
    exact: bool,
    head: bool,
}

fn scan(html: &[u8], sdk_path: &str) -> Result<Found> {
    let exact = Rc::new(Cell::new(false));
    let head = Rc::new(Cell::new(false));
    let depth = Rc::new(Cell::new(0u32));
    let sdk_path = sdk_path.to_owned();
    let script_depth = depth.clone();
    let exact_flag = exact.clone();
    let head_depth = depth.clone();
    let head_flag = head.clone();
    rewrite(
        html,
        vec![
            template_depth(depth),
            element!("script", move |el| {
                // A script inside <template> is not executed.
                if script_depth.get() == 0
                    && el.get_attribute("src").as_deref() == Some(sdk_path.as_str())
                {
                    exact_flag.set(true);
                }
                Ok(())
            }),
            element!("head", move |_el| {
                if head_depth.get() == 0 {
                    head_flag.set(true);
                }
                Ok(())
            }),
        ],
        |_| {},
    )?;
    Ok(Found {
        exact: exact.get(),
        head: head.get(),
    })
}

fn template_depth(
    depth: Rc<Cell<u32>>,
) -> (
    std::borrow::Cow<'static, lol_html::Selector>,
    lol_html::ElementContentHandlers<'static>,
) {
    let opened = depth.clone();
    element!("template", move |el| {
        opened.set(opened.get() + 1);
        let opened = opened.clone();
        el.on_end_tag(end_tag!(move |_end| {
            opened.set(opened.get().saturating_sub(1));
            Ok(())
        }))
    })
}

fn rewrite(
    html: &[u8],
    handlers: Vec<(
        std::borrow::Cow<'static, lol_html::Selector>,
        lol_html::ElementContentHandlers<'static>,
    )>,
    sink: impl FnMut(&[u8]),
) -> Result<()> {
    let mut rewriter = HtmlRewriter::new(
        Settings {
            element_content_handlers: handlers,
            ..Settings::default()
        },
        sink,
    );
    rewriter.write(html)?;
    rewriter.end()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(path: &str) -> String {
        format!(r#"<script type="module" src="{path}"></script>"#)
    }

    fn render(html: &str, path: &str) -> String {
        String::from_utf8(inject(html.as_bytes(), path).unwrap()).unwrap()
    }

    #[test]
    fn injects_at_the_start_of_head_and_before_the_first_element() {
        let path = "/_infuser/sdk/v1.js";
        let script = tag(path);
        assert_eq!(
            render("<head><title>x</title>", path),
            format!("<head>{script}<title>x</title>")
        );
        assert_eq!(
            render("<head lang=\"en\"><title>x</title></head>", path),
            format!("<head lang=\"en\">{script}<title>x</title></head>")
        );
        assert_eq!(render("<p>Play</p>", path), format!("{script}<p>Play</p>"));
        assert_eq!(
            render("<!doctype html><p>Play</p>", path),
            format!("<!doctype html>{script}<p>Play</p>")
        );
        assert_eq!(
            render("<template><head></head></template><p>Play</p>", path),
            format!("{script}<template><head></head></template><p>Play</p>")
        );
    }

    #[test]
    fn an_exact_src_is_left_unchanged_and_a_variant_is_not() {
        let path = "/_infuser/sdk/v1.js";
        let present =
            format!("<head><script type=\"module\" src=\"{path}\"></script><p>Play</p></head>");
        assert_eq!(render(&present, path).as_bytes(), present.as_bytes());
        let single = b"<script src='/_infuser/sdk/v1.js'></script>";
        assert_eq!(inject(single, path).unwrap(), single);
        let query = "<head><script src=\"/_infuser/sdk/v1.js?v=1\"></script></head>";
        let rewritten = render(query, path);
        assert_eq!(rewritten.matches(&tag(path)).count(), 1, "{rewritten}");
        assert!(rewritten.contains("?v=1"), "{rewritten}");
        let commented = "<!-- <script src=\"/_infuser/sdk/v1.js\"></script> --><p>Play</p>";
        assert_eq!(
            render(commented, path),
            format!(
                "<!-- <script src=\"/_infuser/sdk/v1.js\"></script> -->{}<p>Play</p>",
                tag(path)
            )
        );
        let inert = "<template><script src=\"/_infuser/sdk/v1.js\"></script></template><p></p>";
        let rewritten = render(inert, path);
        assert!(rewritten.starts_with(&tag(path)), "{rewritten}");
        assert_eq!(rewritten.matches(&tag(path)).count(), 1, "{rewritten}");
    }

    #[test]
    fn legacy_and_versioned_paths_are_chosen_by_the_caller() {
        let html = "<head><script src=\"/_infuser/sdk.js\"></script></head>";
        assert_eq!(render(html, "/_infuser/sdk.js"), html);
        let versioned = render(html, "/_infuser/sdk/v1.js");
        assert!(
            versioned.contains(&tag("/_infuser/sdk/v1.js")),
            "{versioned}"
        );
        assert!(versioned.contains("/_infuser/sdk.js"), "{versioned}");
        assert_ne!(
            etag(versioned.as_bytes()),
            etag(render(html, "/_infuser/sdk.js").as_bytes())
        );
        assert!(!etag_matches("*", &etag(b"page")));
        let page_etag = etag(b"page");
        assert!(etag_matches(&page_etag, &page_etag));
        assert!(etag_matches(&format!("W/{page_etag}"), &page_etag));
        assert!(!etag_matches("\"mtime\"", &page_etag));
    }
}
