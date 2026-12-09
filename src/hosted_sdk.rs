//! Insert the SDK module into a hosted build's `index.html` while it is served.
//!
//! The stored file stays the engine export. Only a module script whose `src` is
//! exactly the manifest path counts as already present. Pages over
//! [`MAX_BYTES`] are not rewritten; they have to carry that tag themselves.

use anyhow::Result;
use lol_html::{HtmlRewriter, Settings, element, end_tag, html_content::ContentType};
use std::{cell::Cell, rc::Rc};

/// Inlined wasm or base64 past this size is served unchanged.
pub(crate) const MAX_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) fn utf16_bom(bytes: &[u8]) -> bool {
    matches!(bytes, [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..])
}

pub(crate) fn inject(html: &[u8], sdk_path: &str) -> Result<Vec<u8>> {
    if utf16_bom(html) || has_module_script(html, sdk_path)? {
        return Ok(html.to_vec());
    }
    let script = format!(r#"<script type="module" src="{sdk_path}"></script>"#);
    let mut output = Vec::with_capacity(html.len() + script.len());
    let injected = Rc::new(Cell::new(false));
    let flag = injected.clone();
    let markup = script.clone();
    rewrite(
        html,
        vec![element!("*", move |el| {
            if !flag.replace(true) {
                el.before(&markup, ContentType::Html);
            }
            Ok(())
        })],
        |chunk| output.extend_from_slice(chunk),
    )?;
    // No element: keep a leading doctype or BOM, and put the script after it.
    if !injected.get() {
        output.extend_from_slice(script.as_bytes());
    }
    Ok(output)
}

fn has_module_script(html: &[u8], sdk_path: &str) -> Result<bool> {
    let found = Rc::new(Cell::new(false));
    let depth = Rc::new(Cell::new(0u32));
    let flag = found.clone();
    let script_depth = depth.clone();
    let sdk_path = sdk_path.to_owned();
    rewrite(
        html,
        vec![
            template_depth(depth),
            element!("script", move |el| {
                // A script inside <template> does not run. A classic script
                // with the same src does not load this module either.
                let module = el
                    .get_attribute("type")
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("module"));
                if script_depth.get() == 0
                    && module
                    && !el.has_attribute("nomodule")
                    && el.get_attribute("src").as_deref() == Some(sdk_path.as_str())
                {
                    flag.set(true);
                }
                Ok(())
            }),
        ],
        |_| {},
    )?;
    Ok(found.get())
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
            // Strict mode aborts on markup browsers still display, such as
            // <select><style>.
            strict: false,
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
    fn inserts_before_the_first_element() {
        let path = "/_infuser/sdk/v1.js";
        let script = tag(path);
        assert_eq!(
            render("<head><title>x</title>", path),
            format!("{script}<head><title>x</title>")
        );
        assert_eq!(
            render("<head lang=\"en\"><title>x</title></head>", path),
            format!("{script}<head lang=\"en\"><title>x</title></head>")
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
        assert_eq!(
            render("<!doctype html>", path),
            format!("<!doctype html>{script}")
        );
        assert_eq!(
            render("\u{feff}<!doctype html>", path),
            format!("\u{feff}<!doctype html>{script}")
        );
    }

    #[test]
    fn only_a_module_script_suppresses_injection() {
        let path = "/_infuser/sdk/v1.js";
        let present =
            format!("<head><script type=\"module\" src=\"{path}\"></script><p>Play</p></head>");
        assert_eq!(render(&present, path), present);
        let classic = "<script src=\"/_infuser/sdk/v1.js\"></script>";
        let rewritten = render(classic, path);
        assert!(rewritten.starts_with(&tag(path)), "{rewritten}");
        assert!(rewritten.contains(classic), "{rewritten}");
        let nomodule = "<script type=\"module\" nomodule src=\"/_infuser/sdk/v1.js\"></script>";
        assert!(render(nomodule, path).starts_with(&tag(path)));
        let query =
            "<head><script type=\"module\" src=\"/_infuser/sdk/v1.js?v=1\"></script></head>";
        let rewritten = render(query, path);
        assert_eq!(rewritten.matches(&tag(path)).count(), 1, "{rewritten}");
        assert!(rewritten.contains("?v=1"), "{rewritten}");
        let inert = "<template><script type=\"module\" src=\"/_infuser/sdk/v1.js\"></script></template><p></p>";
        let rewritten = render(inert, path);
        assert!(rewritten.starts_with(&tag(path)), "{rewritten}");
    }

    #[test]
    fn legacy_and_versioned_paths_are_chosen_by_the_caller() {
        let html = "<head><script type=\"module\" src=\"/_infuser/sdk.js\"></script></head>";
        assert_eq!(render(html, "/_infuser/sdk.js"), html);
        let versioned = render(html, "/_infuser/sdk/v1.js");
        assert!(
            versioned.starts_with(&tag("/_infuser/sdk/v1.js")),
            "{versioned}"
        );
        assert!(versioned.contains("/_infuser/sdk.js"), "{versioned}");
    }

    #[test]
    fn nonconforming_markup_still_gets_the_script() {
        let path = "/_infuser/sdk/v1.js";
        for html in [
            "<select><style></style></select>",
            "<select><xmp></xmp></select>",
            "<frameset><script></script></frameset>",
        ] {
            let rewritten = render(html, path);
            assert!(rewritten.contains(&tag(path)), "{html} -> {rewritten}");
        }
    }

    #[test]
    fn utf16_bom_is_not_rewritten() {
        let path = "/_infuser/sdk/v1.js";
        for bytes in [[0xFF, 0xFE, b'<', b'p'], [0xFE, 0xFF, b'<', b'p']] {
            assert!(utf16_bom(&bytes));
            assert_eq!(inject(&bytes, path).unwrap(), bytes);
        }
        assert!(!utf16_bom(&[0xEF, 0xBB, 0xBF]));
    }
}
