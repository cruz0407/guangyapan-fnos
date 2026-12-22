// Assets extracted losslessly from legacy a422a06 responses:
// `HTML_PAGE` evaluated as a Python string literal and the exact bytes served
// for the local static routes. They are embedded so the Rust binary does not
// depend on Python source or runtime asset paths.
//
// D27 and D31 are the intentional HTML deviations. D27: the account-dropdown
// row `#userActionBtn` now binds `handleUserAction()` instead of an
// unconditional `confirmLogout()`. The row is relabelled to "🔑 登录" while
// logged out, so the old binding popped the logout confirmation when the user
// clicked login. The dispatcher keeps `confirmLogout()` for the logged-in "🚪 退出"
// label and opens the login modal when logged out.
//
// D31: every folder/directory icon rendered by the embedded page is now a fixed
// yellow inline SVG (`#E0A100`/`#FFC83D`, `.folder-icon`) instead of the 📁
// emoji, whose appearance differs by client/system emoji font. Only folder
// iconography changed; file-type emojis, layout and behavior are untouched.

pub const INDEX_HTML: &[u8] = include_bytes!("../assets/web/index.html");
pub const QRCODE_JS: &[u8] = include_bytes!("../assets/web/qrcode.min.js");
pub const EMPTY_PNG: &[u8] = include_bytes!("../assets/web/empty.png");
pub const BRAND_SVG: &[u8] = include_bytes!("../assets/web/brand_guangya_txt.svg");
pub const BRAND_PNG: &[u8] = include_bytes!("../assets/web/brand_logo_text.png");
// D28: pinned to the official `icon.png` bytes (sha256 e22af...) that the
// installed legacy FPK serves for `/icon.png` and `/icon-256.png`. The source
// tree's `guangyapan/icon-256.png` is the same 256x256 picture but a differently
// encoded PNG (sha256 86208...); the installed Python package only bundles
// `guangyapan/icon.png`, so matching the official bytes keeps the Rust web icon
// identical to the Python version at the byte level.
pub const ICON_256_PNG: &[u8] = include_bytes!("../assets/web/icon-256.png");
pub const FAVICON_ICO: &[u8] = include_bytes!("../assets/web/favicon.ico");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{Sha256, hex_encode};

    fn sha(bytes: &[u8]) -> String {
        hex_encode(&Sha256::digest(bytes))
    }

    fn element_tag<'a>(html: &'a str, id: &str) -> &'a str {
        html.lines()
            .find(|line| line.contains(&format!(r#"id="{id}""#)))
            .unwrap_or_else(|| panic!("missing element id={id}"))
    }

    fn js_function<'a>(html: &'a str, name: &str) -> &'a str {
        let start = html
            .find(&format!("function {name}("))
            .unwrap_or_else(|| panic!("missing JS function {name}"));
        let open = start
            + html[start..]
                .find('{')
                .unwrap_or_else(|| panic!("missing body for {name}"));
        let mut depth = 0usize;
        for (offset, ch) in html[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return &html[start..open + offset + 1];
                    }
                }
                _ => {}
            }
        }
        panic!("unterminated JS function {name}")
    }

    #[test]
    fn embedded_assets_match_pinned_responses() {
        // D27: 440_964 legacy HTML bytes + 3 bytes for
        // `confirmLogout()` -> `handleUserAction()` on `#userActionBtn`.
        // D31: + 5_101 bytes replacing the 📁 emoji folder icons with inline
        // yellow SVG markup/CSS (`getFolderIcon` + `.folder-icon`).
        // All non-HTML assets remain byte-identical to a422a06 responses.
        assert_eq!(INDEX_HTML.len(), 446_068);
        assert_eq!(
            sha(INDEX_HTML),
            "109f5134ca260bcd9e65b7fb969e44230589bc9e560a84448d02617d3ec0ac70"
        );
        assert_eq!(QRCODE_JS.len(), 19_927);
        assert_eq!(
            sha(QRCODE_JS),
            "c541ef06327885a8415bca8df6071e14189b4855336def4f36db54bde8484f36"
        );
        assert_eq!(EMPTY_PNG.len(), 26_330);
        assert_eq!(
            sha(EMPTY_PNG),
            "3a113841ef3143e5a0124074e2cda1a5c11e822b1eac9939c107ed5e228a6a75"
        );
        assert_eq!(BRAND_SVG.len(), 6_898);
        assert_eq!(
            sha(BRAND_SVG),
            "7d994a52ca898b50fbc7c7d892ba08ab9bfd997e5b475a284a40f1df1665a4c9"
        );
        assert_eq!(BRAND_PNG.len(), 68_829);
        assert_eq!(
            sha(BRAND_PNG),
            "c45954a05d3969c6b63b36da59c07c741370a7efdb1fddc25f4bf3cc0fd84d56"
        );
        assert_eq!(ICON_256_PNG.len(), 31_341);
        assert_eq!(
            sha(ICON_256_PNG),
            "e22af54e57756dd581760764f220a32fd3de3051a3f5a40586ef062fbfca8ffc"
        );
        assert_eq!(FAVICON_ICO.len(), 41_962);
        assert_eq!(
            sha(FAVICON_ICO),
            "e05d4aaa5f6d66bbcaadb998aba61089eb4336681298327492d26205f3db4b15"
        );
    }

    #[test]
    fn login_dropdown_row_dispatches_by_account_state_not_unconditional_logout() {
        let html = std::str::from_utf8(INDEX_HTML).expect("HTML is UTF-8");
        let tag = element_tag(html, "userActionBtn");
        // The row whose label initUser changes to "🔑 登录" must use the state
        // dispatcher; binding confirmLogout directly reproduces the D27 bug.
        assert!(
            tag.contains(r#"onclick="handleUserAction()""#),
            "#userActionBtn must dispatch by state: {tag}"
        );
        assert!(
            !tag.contains("confirmLogout"),
            "#userActionBtn must not bind logout directly: {tag}"
        );
        assert_eq!(html.matches(r#"id="userActionBtn""#).count(), 1);

        // Logged-out clicks open the login modal; logged-in clicks still confirm logout.
        let dispatch = js_function(html, "handleUserAction");
        let mut branches = dispatch.split("} else {");
        let logged_in = branches.next().expect("if branch");
        let logged_out = branches.next().expect("else branch");
        assert!(dispatch.contains("if (isLoggedIn)"), "{dispatch}");
        assert!(logged_in.contains("confirmLogout();"), "{dispatch}");
        assert!(logged_out.contains("openLoginModal();"), "{dispatch}");
        assert!(!logged_out.contains("confirmLogout"), "{dispatch}");
        assert!(!logged_out.contains("/api/auth/logout"), "{dispatch}");

        // initUser only rewrites this row's label/style; the binding stays the dispatcher.
        let init = js_function(html, "initUser");
        assert!(
            init.contains(r#"const actionBtn = document.getElementById("userActionBtn");"#),
            "initUser must keep targeting #userActionBtn"
        );
        assert!(init.contains(r#"actionBtn.innerText = "🚪 退出";"#));
        assert!(init.contains(r#"actionBtn.innerText = "🔑 登录";"#));
        assert!(
            !init.contains("onclick"),
            "initUser must not rebind onclick"
        );

        // The explicit settings logout button is unchanged and still the only
        // element that binds confirmLogout directly.
        let settings_logout = element_tag(html, "settingLogoutBtn");
        assert!(
            settings_logout.contains(r#"onclick="confirmLogout()""#),
            "{settings_logout}"
        );
        assert_eq!(html.matches(r#"onclick="confirmLogout()""#).count(), 1);
        assert_eq!(html.matches(r#"id="settingLogoutBtn""#).count(), 1);
    }

    #[test]
    fn folder_rows_render_fixed_svg_icon_without_emoji() {
        let html = std::str::from_utf8(INDEX_HTML).expect("HTML is UTF-8");

        // Shared helper: inline yellow SVG, no external URL, no system emoji font.
        let helper = js_function(html, "getFolderIcon");
        assert!(helper.contains("FOLDER_ICON_SVG"), "{helper}");
        let constant = html
            .lines()
            .find(|line| line.contains("const FOLDER_ICON_SVG ="))
            .expect("missing FOLDER_ICON_SVG constant");
        assert!(constant.contains("<svg"), "{constant}");
        assert!(constant.contains(r#"class="folder-icon""#), "{constant}");
        assert!(constant.contains("#E0A100"), "{constant}");
        assert!(constant.contains("#FFC83D"), "{constant}");
        assert!(!constant.contains("http"), "{constant}");
        assert!(!constant.contains("📁"), "{constant}");

        // CSS keeps the existing em-driven sizing/layout.
        assert!(html.contains(".folder-icon {"));
        let css_start = html.find(".folder-icon {").expect("folder-icon css");
        let css = &html[css_start..css_start + html[css_start..].find('}').unwrap_or(0) + 1];
        assert!(css.contains("width: 1em;"), "{css}");
        assert!(css.contains("height: 1em;"), "{css}");
        assert!(css.contains("flex-shrink: 0;"), "{css}");

        // File list (table + grid), trash list, cloud folder tree, upload
        // transfer list, download modal and STRM modal no longer emit 📁.
        for name in [
            "renderFileList",
            "renderTrashList",
            "renderCloudFolderTree",
            "renderTreeChildrenHtml",
            "renderUploadTransfers",
            "openDownloadModalWithItems",
            "openQuickStrmModal",
            "loadNasFilePickerList",
        ] {
            let source = js_function(html, name);
            assert!(
                !source.contains('📁'),
                "{name} must not render the folder emoji"
            );
            assert!(
                source.contains("getFolderIcon"),
                "{name} must use getFolderIcon"
            );
        }
        // The NAS folder picker keeps the legacy-name 📁 prefix parsing but
        // renders the fixed SVG icon for folders.
        let picker = js_function(html, "loadFolderPickerList");
        assert!(picker.contains("cleanName.startsWith(\"📁\")"));
        assert!(picker.contains("itemIcon = getFolderIcon();"));
        assert!(!picker.contains("itemIcon = \"📁\""));

        // Other file-type icons are unchanged; D27 bindings are untouched.
        for (name, needle) in [
            ("renderFileList", "getFileIcon(item.fileName)"),
            ("renderTrashList", "getFileIcon(item.fileName)"),
            ("openDownloadModalWithItems", "getFileIcon(it.fileName)"),
            ("renderUploadTransfers", "getFileIcon(title)"),
            ("loadNasFilePickerList", "getFileIcon(f.name)"),
            ("openQuickStrmModal", "\"🎬\""),
        ] {
            let source = js_function(html, name);
            assert!(source.contains(needle), "{name} must keep {needle}");
        }
        let file_icon = js_function(html, "getFileIcon");
        for emoji in ["🎬", "🎵", "📦", "📝", "📄"] {
            assert!(file_icon.contains(emoji), "missing file emoji {emoji}");
        }
        let tag = element_tag(html, "userActionBtn");
        assert!(tag.contains(r#"onclick="handleUserAction()""#), "{tag}");
        assert_eq!(html.matches(r#"onclick="confirmLogout()""#).count(), 1);
    }

    #[test]
    fn embedded_html_keeps_legacy_structure_and_api_references() {
        let html = std::str::from_utf8(INDEX_HTML).expect("legacy HTML is UTF-8");
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.ends_with("</html>"));
        for needle in [
            "<script src=\"/qrcode.min.js\"></script>",
            "href=\"/favicon.ico?v=1.1.1\"",
            "src=\"/empty.png\"",
            "src=\"/icon.png?v=1.1.1\"",
            "/api/web-auth/status",
            "/api/settings",
            "/api/web-auth/login",
            "/api/web-auth/password",
        ] {
            assert!(
                html.contains(needle),
                "missing legacy HTML reference: {needle}"
            );
        }
    }
}
