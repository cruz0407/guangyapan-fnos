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
// D31/D57: every folder/directory icon rendered by the embedded page is now a
// fixed inline Material Symbols Rounded Filled SVG (`.folder-icon`,
// viewBox="0 -960 960 960", fill="currentColor") instead of the 📁/📂 emoji,
// whose appearance differs by client/system emoji font. Colors come from CSS:
// light `#D99400`, dark `body[data-theme="dark"]` `#FFC83D`. "新建文件夹"
// buttons use the Material Symbols Rounded `create_new_folder-fill` glyph.
// Icons are from Google Material Symbols (Apache-2.0). Only folder iconography
// changed; file-type emojis, layout and behavior are untouched.
//
// D41: the embedded page now includes `input[type="tel"]` (plus email/url) in
// the shared base control rule, defines `--bg-tertiary` in both themes for the
// SMS +86 prefix, sets `color-scheme` on body, and hides the quick-STRM
// toolbar/row buttons while STRM is disabled.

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

    fn css_block<'a>(html: &'a str, selector: &str) -> &'a str {
        let needle = format!("{selector} {{");
        let start = html
            .find(&needle)
            .unwrap_or_else(|| panic!("missing CSS block {selector}"));
        let end = start
            + html[start..]
                .find('}')
                .unwrap_or_else(|| panic!("unterminated CSS block {selector}"))
            + 1;
        &html[start..end]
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
        // SVG markup/CSS (`getFolderIcon` + `.folder-icon`).
        // D57: folder icons replaced with Google Material Symbols Rounded
        // Filled inline SVG paths (`viewBox="0 -960 960 960"`,
        // `fill="currentColor"`, light `#D99400` / dark `#FFC83D` via CSS);
        // all visible old dual-color SVGs and 📂 emojis removed; "新建文件夹"
        // buttons use `create_new_folder-fill`.
        // D41: + 2_700 bytes for the tel/email/url base input selector, theme
        // `--bg-tertiary`/`color-scheme` tokens, STRM quick-action visibility and
        // page-origin-derived access/STRM URLs (no hardcoded 8998).
        // D50: + 33_376 bytes for the incremental keyed DOM patcher
        // (`incrementalKeyedPatch`) and the no-flash update paths (cloud add
        // insert/diff, file/trash in-place remove + rollback, transfer/upload
        // queue + STRM recent keyed patch, incremental log append), the
        // files-view category drawer (tabs moved out of the header) and the
        // settings `download_buffer_kb` field. All non-HTML assets remain
        // byte-identical to a422a06 responses.
        // D51: + 780 bytes turning the toolbar-right absolute category dropdown
        // into an always-visible in-flow drawer bar below the file toolbar
        // (`文件分类：全部` trigger + max-height/opacity expandable panel with
        // the same 7 chips); no backend/API/filter changes.
        // D53 UI: + 4_695 bytes adding the settings `download_connections`
        // control (0 auto / 1 single / 2..16 manual, 0-16, default 0) next to
        // the download buffer cap, wired into loadSettings/saveTransferLimitSetting/
        // applyTransferLimits (POST only when provided so old 3-arg callers keep
        // their payload). Rust backend is implemented separately.
        // D54 repo-address fix: fallback release URLs now point to
        // github.com/cruz0407/guangyapan-fnos (-2 bytes).
        // D56: the files-view drawer bar (trigger + max-height/opacity panel +
        // toggle/Esc/outside-click JS) is replaced by a persistent single-row
        // category filter bar (`.cat-bar`) that always shows all 7 chips right
        // below the file toolbar; no drawer trigger, no collapse state, no
        // backend/API/filter changes (-4_327 bytes).
        // D58 download pause/resume: transfer cards gain a pause button for
        // downloading/pending/getting_url, a resume button + "已暂停" badge for
        // paused tasks, keep cancel/delete and D50 keyed incremental patching
        // (pauseTransfer/resumeTransfer only patch the changed card).
        // D66 in-app auto update: settings gains "立即更新", progress panel,
        // unsigned-package fingerprint confirmation modal and start/confirm/
        // status poll JS; manual release link stays.
        // D69 server search + account rights: debounced `/api/files/search`
        // full-disk search with type filter/load-more/race guard and the
        // settings account-rights panel (`/api/account/rights`, unknown values
        // shown as 未提供).
        // Pairing-only UI: settings gains the "联动授权" card (pending requests
        // with approve/reject, connected clients with revoke, read-only linked
        // directory); manual token/allowed-roots/server target inputs are gone.
        // D74 integration switch: the "联动授权" card gains an
        // "启用联动接口" checkbox wired to GET/POST /api/integration-config;
        // the disabled notice says "联动接口已关闭..." and no longer instructs
        // users to edit config.json or restart.
        // D80: rate-limit settings text now matches D53/D76/D78 multi-connection
        // and live-refresh behaviour; update retry state trusts server
        // active/stale flags so interrupted updates can be restarted.
        // deleteFile UX: confirmDeleteTransfer/fileDeleteOutcomeNote now mirror
        // the backend fileDeleteStatus (deleted/cleaned/partial/none/skipped/
        // failed) and show concrete reasons instead of a misleading generic
        // "本地文件未删除" when the user asked to delete files.
        // D83 UI audit: error/retry states, accessible dialog/nav/tab/form
        // semantics, 320px settings containment, mobile theme/touch targets,
        // localized upload errors and copy fixes.
        // D87: transfer actions check HTTP status and actual counts.
        // STRM default-off: initial page shows disabled state, missing
        // `enabled` renders off, explicit true enables, switch errors roll back.
        // v1.3.22 transfer list redesign: compact desktop rows / mobile cards,
        // status color badges, accessible progressbars/actions, wrap+copy path,
        // and load-failure retry states for download and upload queues.
        // Download header and list consume the same ordered snapshot.
        // Responsive transfer columns, direction switch, limits and SVG actions.
        // v1.3.26 recycle-bin toolbar: batch actions + search/refresh grouped
        // on the reused transfer controls (44px targets, shared focus ring,
        // danger ink in both themes), retention hint on its own line, mobile
        // rows reflowed as grid cards; ids/handlers/API/confirm flows unchanged.
        // Compact navigation, responsive forms and scrollable mobile dialogs.
        // Phone viewport fallback, compact file actions and page controls.
        // v1.3.29 about page: removed the trailing author credit sentence
        // (` · 由 <strong>chaos</strong> 专为飞牛 fnOS 深度适配打造。`, -70 bytes);
        // the version line keeps only "当前运行版本" and its version slot.
        // Upload limits explain accounting, short bursts and live changes.
        // Header and cloud tasks schedule from completion, not fixed ticks.
        // File organizer dialog, batch controls and keyboard-accessible cloud picker.
        // Read-only UTF-8 text preview: list/grid/selection actions + dialog.
        // Sharing, search and restore controls.
        // Shared control styling, responsive toolbar and grid alignment.
        // Segmented filters, keyboard file actions and preserved file extensions.
        // 1.3.35 cloud-add large-file fix: `loadCloudTasks` normalizes
        // list/tasks/items + live statusCounts-only empty payloads, bounds
        // optimistic cards and shows a retryable error banner; task cards use
        // official status codes and 24 GB+ string sizes.
        // D91 diagnostics switch: settings gains the accessible
        // `settingDownloadDiagnosticsInput` checkbox (role=switch, default off)
        // with hint, live loadSettings backfill and rollback-on-failure
        // toggleDownloadDiagnostics POSTing `download_diagnostics_enabled`.
        assert_eq!(INDEX_HTML.len(), 674_249);
        assert_eq!(
            sha(INDEX_HTML),
            "6c0987b8bc18f3ec7fbd40caa79a147a42585291cdaa661c96212ef39e8c3a84"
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

        // Shared helper: inline Material Symbols Rounded Filled SVG, no external
        // URL, no system emoji font.
        let helper = js_function(html, "getFolderIcon");
        assert!(helper.contains("FOLDER_ICON_SVG"), "{helper}");
        let constant = html
            .lines()
            .find(|line| line.contains("const FOLDER_ICON_SVG ="))
            .expect("missing FOLDER_ICON_SVG constant");
        assert!(constant.contains("<svg"), "{constant}");
        assert!(constant.contains(r#"class="folder-icon""#), "{constant}");
        assert!(
            constant.contains(r#"viewBox="0 -960 960 960""#),
            "{constant}"
        );
        assert!(constant.contains(r#"fill="currentColor""#), "{constant}");
        assert!(
            constant.contains("M140-160q-24 0-42-18.5T80-220v-520q0-23 18-41.5t42-18.5h256q12 0 23.5 5t19.5 13l42 42h339q23 0 41.5 18.5T880-680v460q0 23-18.5 41.5T820-160H140Z"),
            "{constant}"
        );
        assert!(!constant.contains("http"), "{constant}");
        assert!(!constant.contains("#E0A100"), "{constant}");
        assert!(!constant.contains("#FFC83D"), "{constant}");
        assert!(!constant.contains("M3 6.5A2.5"), "{constant}");
        assert!(!constant.contains("📁"), "{constant}");

        // No old dual-color SVG, old path or visible folder emoji is left
        // anywhere in the embedded page; 📁 survives only in the two legacy
        // folder-name prefix parsing lines of `loadFolderPickerList`.
        assert!(!html.contains("#E0A100"), "old light folder color remains");
        assert!(!html.contains("#B37E00"), "old create-folder plus remains");
        assert!(!html.contains("M3 6.5A2.5"), "old folder path remains");
        assert!(!html.contains("📂"), "visible folder emoji remains");
        let legacy_book = html.lines().filter(|l| l.contains("📁")).count();
        assert_eq!(legacy_book, 2, "📁 must only stay in legacy prefix parsing");

        // CSS keeps the existing em-driven sizing/layout and switches color by
        // theme: light #D99400, dark body[data-theme="dark"] #FFC83D.
        assert!(html.contains(".folder-icon {"));
        let css = css_rule_starting_at(html, ".folder-icon {");
        assert!(css.contains("width: 1em;"), "{css}");
        assert!(css.contains("height: 1em;"), "{css}");
        assert!(css.contains("flex-shrink: 0;"), "{css}");
        assert!(css.contains("color: #D99400;"), "{css}");
        assert!(css.contains("fill: currentColor;"), "{css}");
        let dark_css = css_rule_starting_at(html, "body[data-theme=\"dark\"] .folder-icon {");
        assert!(dark_css.contains("color: #FFC83D;"), "{dark_css}");

        // Both "新建文件夹" buttons use the official Material Symbols Rounded
        // create_new_folder-fill path (folder + plus), inline and 1em sized.
        let create_new_folder = "M140-160q-24 0-42-18.5T80-220v-520q0-23 18-41.5t42-18.5h256q12.44 0 23.72 5t19.37 13.09L481-740h339q23 0 41.5 18.5T880-680v460q0 23-18.5 41.5T820-160H140Zm410-250v60q0 12.75 8.68 21.37 8.67 8.63 21.5 8.63 12.82 0 21.32-8.63 8.5-8.62 8.5-21.37v-60h60q12.75 0 21.38-8.68 8.62-8.67 8.62-21.5 0-12.82-8.62-21.32-8.63-8.5-21.38-8.5h-60v-60q0-12.75-8.68-21.38-8.67-8.62-21.5-8.62-12.82 0-21.32 8.62-8.5 8.63-8.5 21.38v60h-60q-12.75 0-21.37 8.68-8.63 8.67-8.63 21.5 0 12.82 8.63 21.32 8.62 8.5 21.37 8.5h60Z";
        assert_eq!(
            html.matches(create_new_folder).count(),
            3,
            "two 新建文件夹 buttons + the 新建网盘文件夹 modal title must use create_new_folder-fill"
        );
        for line in html.lines().filter(|l| l.contains("新建文件夹")) {
            if line.contains("<svg") {
                assert!(line.contains(r#"class="folder-icon""#), "{line}");
            }
        }
        assert!(
            html.contains("Google Material Symbols Rounded (Apache-2.0)"),
            "HTML must keep the Material Symbols attribution comment"
        );

        // File list (table + grid), trash list, cloud folder tree, upload
        // transfer list, download modal and STRM modal no longer emit 📁.
        // D50 moved the file-row/card/upload-card markup into small builders
        // used by the keyed patcher, so check the builders for those renders.
        for name in [
            "buildFileRowHtml",
            "buildFileGridCardHtml",
            "buildTrashRowHtml",
            "renderCloudFolderTree",
            "renderTreeChildrenHtml",
            "buildUploadCardHtml",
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
        // The renderers themselves delegate to those builders.
        let render_files = js_function(html, "renderFileList");
        assert!(render_files.contains("buildFileRowHtml(item, isFileSelected(key))"));
        assert!(render_files.contains("applyFileGridCard(card, item, key)"));
        let render_uploads = js_function(html, "renderUploadTransfers");
        assert!(render_uploads.contains("buildUploadCardHtml(t)"));
        // The NAS folder picker keeps the legacy-name 📁 prefix parsing but
        // renders the fixed SVG icon for folders.
        let picker = js_function(html, "loadFolderPickerList");
        assert!(picker.contains("cleanName.startsWith(\"📁\")"));
        assert!(picker.contains("itemIcon = getFolderIcon();"));
        assert!(!picker.contains("itemIcon = \"📁\""));

        // Other file-type icons are unchanged; D27 bindings are untouched.
        for (name, needle) in [
            ("buildFileRowHtml", "getFileIcon(item.fileName)"),
            ("buildFileGridCardHtml", "getFileIcon(item.fileName)"),
            ("buildTrashRowHtml", "getFileIcon(item.fileName)"),
            ("openDownloadModalWithItems", "getFileIcon(it.fileName)"),
            ("buildUploadCardHtml", "getFileIcon(title)"),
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

    fn css_rule_starting_at<'a>(html: &'a str, selector: &str) -> &'a str {
        let start = html
            .find(selector)
            .unwrap_or_else(|| panic!("missing CSS selector: {selector}"));
        let end = start
            + html[start..]
                .find('}')
                .unwrap_or_else(|| panic!("unterminated CSS rule: {selector}"));
        &html[start..=end]
    }

    #[test]
    fn sms_phone_input_shares_base_control_style_and_theme_tokens() {
        let html = std::str::from_utf8(INDEX_HTML).expect("HTML is UTF-8");

        // D41: the base control rule must include text-like tel/email/url inputs
        // alongside text/password/search so #inputSmsPhone gets the same
        // background, 1px solid border, radius, padding, text color and focus
        // ring as #inputSmsCode instead of native browser chrome.
        let base_rule =
            css_rule_starting_at(html, "input[type=\"text\"],\n    input[type=\"password\"],");
        for selector in [
            "input[type=\"text\"],",
            "input[type=\"password\"],",
            "input[type=\"search\"],",
            "input[type=\"tel\"],",
            "input[type=\"email\"],",
            "input[type=\"url\"],",
            "textarea,",
            "select {",
        ] {
            assert!(
                base_rule.contains(selector),
                "base control rule missing {selector}: {base_rule}"
            );
        }
        for decl in [
            "background: var(--bg-input);",
            "border: 1px solid var(--border);",
            "border-radius: var(--radius-sm);",
            "color: var(--text-main);",
            "padding: 8px 12px;",
            "font-size: 13px;",
        ] {
            assert!(
                base_rule.contains(decl),
                "base control rule missing {decl}: {base_rule}"
            );
        }

        // Focus state stays shared for all text-like controls: brand border +
        // orange halo, card background.
        let focus_rule = css_rule_starting_at(html, "input:focus, textarea:focus, select:focus {");
        for decl in [
            "border-color: var(--brand);",
            "background: var(--bg-card);",
            "box-shadow: 0 0 0 3px var(--brand-alpha-15);",
        ] {
            assert!(
                focus_rule.contains(decl),
                "focus rule missing {decl}: {focus_rule}"
            );
        }

        // SMS phone remains type=tel with its 11-digit sanitizer; SMS code stays
        // type=text so both fields are covered by the same base rule above.
        let phone_tag = element_tag(html, "inputSmsPhone");
        assert!(phone_tag.contains(r#"type="tel""#), "{phone_tag}");
        assert!(
            phone_tag.contains(
                r#"oninput="this.value=this.value.replace(/[^0-9]/g,'').slice(0,11); clearSmsLoginMsg();""#
            ),
            "{phone_tag}"
        );
        let code_tag = element_tag(html, "inputSmsCode");
        assert!(code_tag.contains(r#"type="text""#), "{code_tag}");

        // Both themes must define --bg-tertiary so the +86 prefix never uses an
        // undefined fallback, and native controls follow the active color scheme.
        for marker in [":root {", "body[data-theme=\"dark\"] {"] {
            let block = css_rule_starting_at(html, marker);
            assert!(
                block.contains("--bg-tertiary:"),
                "{marker} missing --bg-tertiary"
            );
            assert!(block.contains("--bg-input:"), "{marker} missing --bg-input");
            assert!(block.contains("--bg-card:"), "{marker} missing --bg-card");
            assert!(block.contains("--border:"), "{marker} missing --border");
        }
        let dark_block = css_rule_starting_at(html, "body[data-theme=\"dark\"] {");
        assert!(dark_block.contains("color-scheme: dark;"), "{dark_block}");
        let body_rule = css_rule_starting_at(html, "    body {\n      background: var(--bg-body);");
        assert!(body_rule.contains("color-scheme: light;"), "{body_rule}");
        assert!(html.contains("background: var(--bg-tertiary);"));
        assert!(
            !html.contains("var(--bg-tertiary,"),
            "+86 prefix must use the defined --bg-tertiary token without fallback"
        );
    }

    #[test]
    fn strm_quick_actions_hide_when_strm_disabled() {
        let html = std::str::from_utf8(INDEX_HTML).expect("HTML is UTF-8");

        // Toolbar "生成 STRM" button has a stable id and still opens the quick generator.
        let toolbar = element_tag(html, "toolbarQuickStrmBtn");
        assert!(
            toolbar.contains(r#"onclick="openQuickStrmModalForCurrentDir()""#),
            "{toolbar}"
        );
        let toolbar_pos = html
            .find(r#"id="toolbarQuickStrmBtn""#)
            .expect("toolbarQuickStrmBtn id");
        let toolbar_end = toolbar_pos
            + html[toolbar_pos..]
                .find("</button>")
                .expect("toolbarQuickStrmBtn close tag");
        assert!(html[toolbar_pos..toolbar_end].contains("生成 STRM"));

        // Folder and video row STRM buttons carry .row-strm-btn (in the row
        // builder used by the keyed patcher); renderFileList syncs visibility
        // on entry and after the rows are patched.
        let row_builder = js_function(html, "buildFileRowHtml");
        assert_eq!(
            row_builder.matches("row-strm-btn").count(),
            2,
            "folder and video STRM row buttons must both carry .row-strm-btn"
        );
        let render = js_function(html, "renderFileList");
        assert!(row_builder.contains(
            "openQuickStrmModal('${item.fileId}', '${escapeJsAttr(item.fileName)}', true)"
        ));
        assert!(row_builder.contains(
            "openQuickStrmModal('${item.fileId}', '${escapeJsAttr(item.fileName)}', false)"
        ));
        assert!(
            render
                .matches("refreshStrmQuickActionVisibility();")
                .count()
                >= 2,
            "renderFileList must sync quick-STRM visibility"
        );

        let sync = js_function(html, "refreshStrmQuickActionVisibility");
        assert!(sync.contains("strmState.enabled !== true"), "{sync}");
        assert!(
            sync.contains(r#"document.getElementById("toolbarQuickStrmBtn")"#),
            "{sync}"
        );
        assert!(
            sync.contains(r#"document.querySelectorAll(".row-strm-btn")"#),
            "{sync}"
        );
        assert!(
            sync.contains(r#"toolbarBtn.style.display = hidden ? "none" : "";"#),
            "{sync}"
        );
        assert!(
            sync.contains(r#"btn.style.display = hidden ? "none" : "";"#),
            "{sync}"
        );

        // Toggling the settings switch applies the state immediately without a
        // page refresh; the settings switch and maintenance actions stay intact.
        let apply = js_function(html, "applyStrmEnabledState");
        assert!(apply.contains("const on = enabled === true;"), "{apply}");
        assert!(apply.contains("strmState.enabled = on;"), "{apply}");
        assert!(
            apply.contains("refreshStrmQuickActionVisibility();"),
            "{apply}"
        );
        assert!(apply.contains("sw.checked = on;"), "{apply}");
        let load = js_function(html, "loadStrmView");
        assert!(
            load.contains("strmState.enabled = cfg.enabled === true;"),
            "{load}"
        );
        assert!(!load.contains("cfg.enabled !== false"), "{load}");
        for (id, needle) in [
            ("strmEnabledText", "已关闭"),
            ("strmTopStatusBadge", "⏸ 已关闭"),
            ("strmStartSyncBtn", "⏸ STRM 已关闭"),
        ] {
            let tag = element_tag(html, id);
            assert!(tag.contains(needle), "{id} initial state: {tag}");
        }
        let start_tag = element_tag(html, "strmStartSyncBtn");
        assert!(start_tag.contains("disabled"), "{start_tag}");
        let banner_tag = element_tag(html, "strmDisabledBanner");
        assert!(banner_tag.contains("display: flex"), "{banner_tag}");
        let toolbar_tag = element_tag(html, "toolbarQuickStrmBtn");
        assert!(toolbar_tag.contains("display: none"), "{toolbar_tag}");
        let toggle = js_function(html, "onStrmEnabledSwitchChange");
        assert!(
            toggle.contains("el.checked = strmState.enabled === true;"),
            "{toggle}"
        );
        assert!(
            toggle.contains("if (!res.ok || d.error || d.success === false)"),
            "{toggle}"
        );
        let switch_tag = element_tag(html, "strmEnabledSwitch");
        assert!(
            switch_tag.contains("onStrmEnabledSwitchChange"),
            "{switch_tag}"
        );
        let clear_tag = element_tag(html, "strmClearFilesBtn");
        assert!(
            clear_tag.contains("clearGeneratedStrmFiles()"),
            "{clear_tag}"
        );
        let start_tag = element_tag(html, "strmStartSyncBtn");
        assert!(start_tag.contains("triggerFullStrmSync()"), "{start_tag}");
    }

    #[test]
    fn access_and_strm_urls_follow_current_page_port_without_hardcoded_8998() {
        let html = std::str::from_utf8(INDEX_HTML).expect("HTML is UTF-8");

        // The Rust embedded UI must not hardcode the legacy Python port anywhere.
        assert!(
            !html.contains("8998"),
            "embedded UI still hardcodes the legacy 8998 port"
        );

        // Shared helpers derive protocol/hostname/port/origin from window.location.
        let info = js_function(html, "getCurrentWebAccessInfo");
        assert!(info.contains("window.location"), "{info}");
        assert!(info.contains("loc.origin"), "{info}");
        assert!(info.contains("loc.port"), "{info}");
        assert!(info.contains("resolvedOrigin"), "{info}");
        let build = js_function(html, "buildAccessUrlForHost");
        assert!(build.contains("getCurrentWebAccessInfo()"), "{build}");
        assert!(build.contains("info.protocol"), "{build}");
        assert!(build.contains("info.explicitPort"), "{build}");

        // Settings about card shows the live origin/port, with a non-misleading
        // "当前端口" label and a dynamic port element.
        let port_tag = element_tag(html, "aboutWebAccessPort");
        assert!(html.contains("当前端口:"), "{port_tag}");
        assert!(
            !html.contains("默认端口:"),
            "port label must not claim a fixed default"
        );
        let link_tag = element_tag(html, "aboutWebAccessLink");
        assert!(!link_tag.contains("127.0.0.1"), "{link_tag}");
        let settings = js_function(html, "loadSettings");
        assert!(
            settings.contains("const accessInfo = getCurrentWebAccessInfo();"),
            "{settings}"
        );
        assert!(
            settings.contains("const directUrl = accessInfo.origin;"),
            "{settings}"
        );
        assert!(
            settings.contains("if (portEl) { portEl.innerText = accessInfo.port; }"),
            "{settings}"
        );

        // STRM base-url fallback and auto-fill follow the current page origin;
        // a user-saved cfg.base_url is still preferred unchanged.
        let strm_load = js_function(html, "loadStrmView");
        assert!(
            strm_load.contains("strmState.baseUrl = cfg.base_url || buildAccessUrlForHost("),
            "{strm_load}"
        );
        assert!(
            strm_load
                .contains(r#"baseUrlInput.placeholder = buildAccessUrlForHost("192.168.x.x");"#),
            "{strm_load}"
        );
        let auto_fill = js_function(html, "autoFillStrmBaseUrl");
        assert!(
            auto_fill.contains("const url = buildAccessUrlForHost(hostIp);"),
            "{auto_fill}"
        );
        assert!(!auto_fill.contains("8998"), "{auto_fill}");
        let base_tag = element_tag(html, "strmBaseUrlInput");
        assert!(!base_tag.contains("8998"), "{base_tag}");
        assert!(
            base_tag.contains("placeholder=\"http://192.168.x.x\""),
            "{base_tag}"
        );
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

    #[test]
    fn d50_lists_patch_incrementally_with_category_drawer_and_download_buffer_field() {
        let html = std::str::from_utf8(INDEX_HTML).expect("HTML is UTF-8");

        // Shared keyed patcher exists and every hot list render uses it instead
        // of wiping its container.
        let patch = js_function(html, "incrementalKeyedPatch");
        assert!(patch.contains("incrementalKey"), "{patch}");
        assert!(patch.contains("incrementalSignature"), "{patch}");
        assert!(patch.contains("insertBefore"), "{patch}");

        let cloud = js_function(html, "renderOfflineTasks");
        assert!(cloud.contains("incrementalKeyedPatch(container"), "{cloud}");
        assert!(
            !cloud.contains("container.innerHTML = \"\""),
            "cloud task list must not clear the container"
        );
        let cloud_load = js_function(html, "loadCloudTasks");
        assert!(cloud_load.contains("carried"), "{cloud_load}");
        assert!(cloud_load.contains("_optimistic"), "{cloud_load}");
        let submit = js_function(html, "confirmSubmitCloudAdd");
        assert!(
            submit.contains("switchView(\"offline\", { skipLoad: true })"),
            "{submit}"
        );
        assert!(submit.contains("upsertOfflineTask({"), "{submit}");
        assert!(submit.contains("taskId: d.data.taskId"), "{submit}");
        assert!(
            !submit.contains("loadCloudTasks();"),
            "cloud add submit must not fire a second list request"
        );
        // Cloud operations update the card in place with rollback.
        let pause = js_function(html, "pauseOfflineTask");
        assert!(pause.contains("upsertOfflineTask(prevTask)"), "{pause}");
        let retry = js_function(html, "retryOfflineTask");
        assert!(retry.contains("upsertOfflineTask(prevTask)"), "{retry}");
        let delete_cloud = js_function(html, "confirmDeleteCloudTask");
        assert!(
            delete_cloud.contains("removeOfflineTaskLocal"),
            "{delete_cloud}"
        );
        assert!(
            delete_cloud.contains("restoreOfflineTasks(removal.snapshot)"),
            "{delete_cloud}"
        );
        assert!(
            !delete_cloud.contains("loadCloudTasks();"),
            "cloud delete must patch locally"
        );
        let clear = js_function(html, "clearOfflineTaskRecords");
        assert!(clear.contains("restoreOfflineTasks(snapshot)"), "{clear}");
        assert!(
            clear.contains("if (d.failed) loadCloudTasks();"),
            "partial clear failure reconciles, success patches locally"
        );
        assert!(
            clear.contains(
                "allOfflineTasks = allOfflineTasks.filter(t => !recordIds.has(String(t.taskId)))"
            ),
            "clear removes finished/failed records in place"
        );

        // File list: keyed patch + in-place delete without loading placeholder.
        let files = js_function(html, "renderFileList");
        assert!(files.contains("incrementalKeyedPatch(tbody"), "{files}");
        assert!(files.contains("incrementalKeyedPatch(grid"), "{files}");
        assert!(
            !files.contains("tbody.innerHTML = \"\";"),
            "file table must not wipe the container"
        );
        let del = js_function(html, "deleteFile");
        assert!(del.contains("removeFileRowsInPlace([fileId])"), "{del}");
        assert!(del.contains("restoreFileListState(snapshot)"), "{del}");
        assert!(!del.contains("loadFiles("), "deleteFile must not reload");
        let batch_del = js_function(html, "promptBatchDelete");
        assert!(
            batch_del.contains("removeFileRowsInPlace(ids)"),
            "{batch_del}"
        );
        assert!(
            batch_del.contains("restoreFileListState(snapshot)"),
            "{batch_del}"
        );
        assert!(
            !batch_del.contains("loadFiles("),
            "batch delete must not reload"
        );
        let load_files = js_function(html, "loadFiles");
        assert!(
            load_files.contains("const keepDom = !resetList;"),
            "{load_files}"
        );

        // Trash: keyed rows, optimistic removal + rollback, no loadTrashFiles reload.
        let trash = js_function(html, "renderTrashList");
        assert!(trash.contains("incrementalKeyedPatch(tbody"), "{trash}");
        for name in ["deleteSingleTrash", "restoreSingleTrash"] {
            let src = js_function(html, name);
            assert!(
                src.contains("removeTrashItemsOptimistically"),
                "{name}: {src}"
            );
            assert!(
                src.contains("restoreTrashSnapshot(snapshot)"),
                "{name}: {src}"
            );
            assert!(!src.contains("loadTrashFiles()"), "{name} must not reload");
        }

        // Queues and STRM recent rows patch by key; logs append incrementally.
        let transfers = js_function(html, "renderTransfers");
        assert!(
            transfers.contains("incrementalKeyedPatch(c, rows"),
            "{transfers}"
        );
        let uploads = js_function(html, "renderUploadTransfers");
        assert!(
            uploads.contains("incrementalKeyedPatch(c, displayList"),
            "{uploads}"
        );
        let strm = js_function(html, "renderStrmStatus");
        assert!(strm.contains("incrementalKeyedPatch(rContainer"), "{strm}");
        let logs = js_function(html, "loadLogs");
        assert!(logs.contains("insertAdjacentHTML(\"beforeend\""), "{logs}");

        // Category filter bar: moved out of the header into the files view and
        // since D56 always visible (no drawer trigger / collapse container).
        assert!(
            !html.contains("<div class=\"header-center\">\n        <div class=\"cat-tabs\""),
            "legacy header category tabs still present"
        );
        for gone in [
            "categoryDrawer",
            "categoryDrawerWrap",
            "categoryDrawerToggleBtn",
            "categoryDrawerToggleLabel",
            "cat-drawer",
            "toggleCategoryDrawer",
            "setCategoryDrawerOpen",
            "syncCategoryDrawerUI",
            "getCategoryLabel",
            "文件分类：",
        ] {
            assert!(!html.contains(gone), "drawer remnant still present: {gone}");
        }
        let bar_tag = element_tag(html, "categoryBar");
        assert!(bar_tag.contains("class=\"cat-bar\""), "{bar_tag}");
        let tabs_tag = element_tag(html, "categoryTabsNav");
        assert!(tabs_tag.contains("class=\"cat-tabs\""), "{tabs_tag}");
        assert!(tabs_tag.contains("role=\"tablist\""), "{tabs_tag}");
        // D56: the persistent bar lives in normal document flow inside
        // #view-files, right after the file toolbar and before the breadcrumbs,
        // so the card overflow:hidden can never clip the chips.
        let toolbar_start = html
            .find("<div class=\"file-toolbar\">")
            .unwrap_or_else(|| panic!("missing file toolbar"));
        let bar_marker = html
            .find("<!-- D56: persistent single-row category filter bar")
            .unwrap_or_else(|| panic!("missing D56 persistent category bar marker"));
        assert!(
            bar_marker > toolbar_start,
            "category bar must follow the file toolbar"
        );
        let toolbar_markup = &html[toolbar_start..bar_marker];
        assert!(
            !toolbar_markup.contains("cat-bar"),
            "category bar must not sit inside the file toolbar"
        );
        assert!(
            !toolbar_markup.contains("categoryBar"),
            "category bar must not sit inside the file toolbar"
        );
        let bar_pos = html
            .find("id=\"categoryBar\"")
            .unwrap_or_else(|| panic!("missing category bar"));
        let grid_btn_pos = html
            .find("id=\"viewModeGridBtn\"")
            .unwrap_or_else(|| panic!("missing view switcher"));
        let breadcrumbs_pos = html
            .find("id=\"breadcrumbs\"")
            .unwrap_or_else(|| panic!("missing breadcrumbs"));
        assert!(
            bar_pos > grid_btn_pos,
            "category bar must come after the file toolbar controls"
        );
        assert!(
            bar_pos < breadcrumbs_pos,
            "category bar must come before the breadcrumbs/table"
        );
        let bar_css = css_block(html, ".cat-bar");
        assert!(bar_css.contains("display: block;"), "{bar_css}");
        assert!(bar_css.contains("position: static;"), "{bar_css}");
        assert!(!bar_css.contains("position: absolute"), "{bar_css}");
        assert!(!bar_css.contains("max-height: 0"), "{bar_css}");
        assert!(!bar_css.contains("opacity: 0"), "{bar_css}");
        let bar_tabs_css = css_block(html, ".cat-bar .cat-tabs");
        assert!(
            bar_tabs_css.contains("flex-wrap: nowrap;"),
            "{bar_tabs_css}"
        );
        assert!(bar_tabs_css.contains("overflow-x: auto;"), "{bar_tabs_css}");
        assert!(
            html.contains(".cat-bar .cat-tabs {\n        flex-wrap: wrap;"),
            "mobile media query must let the chips wrap so all 7 stay readable"
        );
        assert_eq!(html.matches("class=\"cat-tab-item").count(), 7);
        assert!(
            html.contains("function syncCategoryBarUI("),
            "missing persistent category bar sync"
        );
        let switch_cat = js_function(html, "switchCategory");
        assert!(switch_cat.contains("syncCategoryBarUI();"), "{switch_cat}");
        assert!(
            !switch_cat.contains("setCategoryDrawerOpen"),
            "{switch_cat}"
        );

        // Settings: download_buffer_kb input, validation and POST wiring.
        let buf_tag = element_tag(html, "settingDownloadBufferInput");
        assert!(buf_tag.contains("min=\"64\""), "{buf_tag}");
        assert!(buf_tag.contains("max=\"8192\""), "{buf_tag}");
        assert!(buf_tag.contains("value=\"512\""), "{buf_tag}");
        let apply = js_function(html, "applyTransferLimits");
        assert!(
            apply.contains("payload.download_buffer_kb = bufferKb"),
            "{apply}"
        );
        let save = js_function(html, "saveTransferLimitSetting");
        assert!(save.contains("parseDownloadBufferKbInput"), "{save}");
        assert!(
            save.contains("applyTransferLimits(dl, ul, bufferKb, connections)"),
            "{save}"
        );
        let parse = js_function(html, "parseDownloadBufferKbInput");
        assert!(parse.contains("DOWNLOAD_BUFFER_KB_MIN"), "{parse}");
        assert!(parse.contains("DOWNLOAD_BUFFER_KB_MAX"), "{parse}");
        let load_settings = js_function(html, "loadSettings");
        assert!(
            load_settings.contains("d.download_buffer_kb"),
            "{load_settings}"
        );

        // D53 UI: download_connections control next to the buffer cap (0 auto,
        // 0-16, default 0), validated, posted with the limits and backfilled.
        let conn_tag = element_tag(html, "settingDownloadConnectionsInput");
        assert!(conn_tag.contains("min=\"0\""), "{conn_tag}");
        assert!(conn_tag.contains("max=\"16\""), "{conn_tag}");
        assert!(conn_tag.contains("step=\"1\""), "{conn_tag}");
        assert!(conn_tag.contains("value=\"0\""), "{conn_tag}");
        assert!(
            html.contains("下载连接数（多连接 Range 分片）"),
            "missing connections row title"
        );
        let connections_hint = "多连接 Range 分片，仅支持 Range 的大文件生效，仍受总下载限速；连接越多占用更多连接/内存；0 自动（0-16，默认 0）";
        assert!(
            html.contains(connections_hint),
            "missing connections hint: {connections_hint}"
        );
        let normalize_conn = js_function(html, "normalizeDownloadConnections");
        assert!(
            normalize_conn.contains("DOWNLOAD_CONNECTIONS_MIN"),
            "{normalize_conn}"
        );
        assert!(
            normalize_conn.contains("DOWNLOAD_CONNECTIONS_MAX"),
            "{normalize_conn}"
        );
        assert!(
            normalize_conn.contains("DOWNLOAD_CONNECTIONS_DEFAULT"),
            "{normalize_conn}"
        );
        let parse_conn = js_function(html, "parseDownloadConnectionsInput");
        assert!(parse_conn.contains("下载连接数必须为"), "{parse_conn}");
        assert!(parse_conn.contains("下载连接数范围"), "{parse_conn}");
        assert!(
            apply.contains(
                "payload.download_connections = normalizeDownloadConnections(connections)"
            ),
            "{apply}"
        );
        assert!(save.contains("parseDownloadConnectionsInput"), "{save}");
        assert!(
            load_settings.contains("d.download_connections"),
            "{load_settings}"
        );
        assert!(
            load_settings.contains("settingDownloadConnectionsInput"),
            "{load_settings}"
        );
    }
    #[test]
    fn d58_transfer_cards_expose_pause_resume_without_breaking_keyed_updates() {
        let html = std::str::from_utf8(INDEX_HTML).unwrap();
        for needle in [
            "function pauseTransfer(",
            "function resumeTransfer(",
            "/api/transfers/pause",
            "/api/transfers/resume",
            "⏸️ 暂停",
            "▶️ 继续",
            "已暂停",
        ] {
            assert!(html.contains(needle), "missing {needle}");
        }
        let card = js_function(html, "buildTransferCardHtml");
        assert!(card.contains("isPaused"), "{card}");
        assert!(card.contains("canPause"), "{card}");
        assert!(card.contains("pauseTransfer("), "{card}");
        assert!(card.contains("resumeTransfer("), "{card}");
        let render = js_function(html, "renderTransfers");
        assert!(render.contains("incrementalKeyedPatch(c, rows"), "{render}");
        assert!(render.contains("t.status === \"paused\""), "{render}");
        let pause = js_function(html, "pauseTransfer");
        assert!(pause.contains("/api/transfers/pause"), "{pause}");
        assert!(pause.contains("taskId"), "{pause}");
        let resume = js_function(html, "resumeTransfer");
        assert!(resume.contains("/api/transfers/resume"), "{resume}");
        assert!(resume.contains("taskId"), "{resume}");
    }
    #[test]
    fn pairing_ui_shows_requests_clients_and_no_manual_token_inputs() {
        let html = std::str::from_utf8(INDEX_HTML).unwrap();
        for needle in [
            "id=\"integrationPendingList\"",
            "id=\"integrationClientList\"",
            "id=\"integrationDisabledNotice\"",
            "id=\"integrationEnabledToggle\"",
            "function loadIntegrationAuth(",
            "function toggleIntegrationEnabled(",
            "function approveIntegrationRequest(",
            "function rejectIntegrationRequest(",
            "function revokeIntegrationClient(",
            "/api/integration-config",
            "/api/integration/pair/requests",
            "/api/integration/clients",
            "启用联动接口",
            "联动接口已关闭，打开开关后外部客户端即可发起配对",
            "联动授权",
            "建议联动目录",
            "联动目录（只读）",
        ] {
            assert!(html.contains(needle), "missing {needle}");
        }
        for forbidden in [
            "id=\"settingIntegrationToken\"",
            "id=\"settingAllowedRoots\"",
            "id=\"settingIntegrationTargetDir\"",
            "id=\"settingIntegrationTokenHash\"",
            "请在 config.json 的 integration 中开启 enabled",
        ] {
            assert!(
                !html.contains(forbidden),
                "manual token input must be gone: {forbidden}"
            );
        }
    }

    #[test]
    fn d69_ui_exposes_server_search_and_account_rights_without_fabricating_values() {
        let html = std::str::from_utf8(INDEX_HTML).unwrap();
        for needle in [
            "id=\"fileSearchInput\"",
            "oninput=\"handleSearch(this.value)\"",
            "id=\"fileSearchTypeSelect\"",
            "id=\"fileSearchLoadMoreBar\"",
            "id=\"fileSearchLoadMoreBtn\"",
            "function runFileSearch(",
            "function loadMoreFileSearch(",
            "/api/files/search?",
            "AbortController",
            "id=\"settingAccountRightsStatus\"",
            "id=\"accountRightsSpace\"",
            "id=\"accountRightsUploadTraffic\"",
            "id=\"accountRightsHighSpeedTraffic\"",
            "id=\"accountRightsMembership\"",
            "id=\"accountRightsCapabilities\"",
            "function renderAccountRights(",
            "function refreshAccountRights(",
            "/api/account/rights",
            "未提供",
        ] {
            assert!(html.contains(needle), "missing {needle}");
        }
        let search = js_function(html, "runFileSearch");
        assert!(!search.contains("parentId"), "{search}");
        assert!(!search.contains("params.set(\"parentId\""), "{search}");
        assert!(search.contains("AbortController"), "{search}");
        assert!(search.contains("fileSearchSeq"), "{search}");
        let render = js_function(html, "renderAccountRights");
        assert!(render.contains("未提供"), "{render}");
        assert!(!render.contains("|| 0"), "{render}");
    }

    #[test]
    fn transfer_list_redesign_keeps_compact_accessible_rows_and_error_retry() {
        let html = std::str::from_utf8(INDEX_HTML).unwrap();
        for needle in [
            ".task-card.transfer-list-card {",
            ".transfer-row {",
            "grid-template-columns: minmax(0, 1fr) auto;",
            "grid-template-columns: var(--transfer-columns);",
            "--transfer-columns: minmax(0, 1fr) minmax(180px, 27%) 150px 132px;",
            ".transfer-row__badge::before",
            "background: var(--fill);",
            "id=\"clearDlHistory\"",
            "id=\"clearUpHistory\"",
            "#view-transfers :focus-visible",
            ".transfer-row__name {",
            "text-overflow: ellipsis;",
            "overflow-wrap: anywhere;",
            "/* Transfer list: stacked compact cards with 44px touch targets */",
            "width: 44px; height: 44px;",
            "min-height: 44px;",
            "id=\"transferDownloadSection\"",
            "id=\"transferUploadSection\"",
            "id=\"transfersListContainer\"",
            "id=\"uploadTransfersListContainer\"",
            "正在加载下载任务...",
            "正在加载上传任务...",
            "function copyTransferPath(",
            "加载下载任务失败",
            "加载上传任务失败",
        ] {
            assert!(html.contains(needle), "missing {needle}");
        }
        let card = js_function(html, "buildTransferCardHtml");
        for needle in [
            "transfer-row--${statusKey}",
            "role=\"progressbar\"",
            "aria-valuenow=\"${pctWidth}\"",
            "aria-label=\"暂停下载",
            "aria-label=\"取消下载",
            "aria-label=\"删除任务",
            "aria-label=\"复制保存路径\"",
            "copyTransferPath(",
            "status-badge ${badgeClass}",
            "transfer-action-btn--delete",
            "保存路径:",
            "transfer-row__pct",
        ] {
            assert!(card.contains(needle), "missing {needle}");
        }
        let upload = js_function(html, "buildUploadCardHtml");
        for needle in [
            "transfer-row transfer-row--${statusKey} transfer-row--upload",
            "role=\"progressbar\"",
            "aria-label=\"上传进度\"",
            "aria-label=\"取消上传",
            "transfer-row__pct",
            "if (isFailed || isCancelled) pct = 0;",
        ] {
            assert!(upload.contains(needle), "missing {needle}");
        }
        let render = js_function(html, "renderTransfers");
        assert!(render.contains("incrementalKeyedPatch(c, rows"), "{render}");
        assert!(render.contains("transfer-state--error"), "{render}");
        assert!(render.contains("transfer-state--empty"), "{render}");
        assert!(render.contains("加载下载任务失败"), "{render}");
        assert!(render.contains("onclick=\"loadTransfers()\""), "{render}");
        assert!(render.contains("t.status === \"paused\""), "{render}");
        let render_up = js_function(html, "renderUploadTransfers");
        assert!(
            render_up.contains("incrementalKeyedPatch(c, displayList"),
            "{render_up}"
        );
        assert!(render_up.contains("加载上传任务失败"), "{render_up}");
        let load = js_function(html, "loadTransfers");
        assert!(load.contains("if (!res.ok) throw new Error"), "{load}");
        assert!(load.contains("transferLoadError ="), "{load}");
        let load_up = js_function(html, "loadUploadTransfers");
        assert!(
            load_up.contains("if (!res.ok) throw new Error"),
            "{load_up}"
        );
        assert!(load_up.contains("uploadTransferLoadError ="), "{load_up}");
        for needle in [
            "pauseTransfer(",
            "resumeTransfer(",
            "retryTransfer(",
            "cancelTransfer(",
            "deleteTransfer(",
            "cancelUploadTask(",
            "cancelAllTransfers()",
            "clearCompletedDownloads()",
        ] {
            assert!(html.contains(needle), "missing {needle}");
        }
    }

    #[test]
    fn recycle_bin_toolbar_reuses_transfer_controls_and_keeps_actions_named() {
        let html = std::str::from_utf8(INDEX_HTML).expect("HTML is UTF-8");
        for needle in [
            // Toolbar reuses the transfer control sizing and focus ring.
            "#view-trash button, #trashSearchInput,",
            "#view-trash :focus-visible, #view-transfers :focus-visible { outline: 2px solid var(--accent-ink); outline-offset: -2px; }",
            ".trash-toolbar { padding: 16px 20px 12px; border-bottom: 1px solid var(--border-subtle); }",
            ".trash-tools, .trash-actions, .trash-query { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }",
            "#view-trash .trash-danger { color: var(--danger-ink); }",
            "#view-trash #trashBatchRestoreBtn:enabled",
            "#view-trash button:disabled { color: var(--text-muted); background: var(--bg-input); cursor: not-allowed; }",
            // Named group, search field, select-all and selected-count live region.
            "<div class=\"trash-toolbar\" role=\"group\" aria-label=\"回收站操作\">",
            "id=\"trashBatchRestoreBtn\" onclick=\"batchRestoreTrash()\" disabled title=\"将勾选的文件或文件夹还原恢复至原网盘目录\"",
            "class=\"trash-danger\" id=\"trashBatchDeleteBtn\" onclick=\"batchDeleteTrash()\" disabled title=\"彻底删除勾选的项目，无法撤销\"",
            "class=\"trash-danger trash-clear\" onclick=\"confirmClearTrash()\"",
            "<input type=\"search\" id=\"trashSearchInput\" aria-label=\"搜索回收站文件\" placeholder=\"搜索回收站文件\" oninput=\"handleTrashSearch(this.value)\">",
            "<button onclick=\"loadTrashFiles(true)\" title=\"刷新回收站列表\">",
            "<p>文件保留约 100 天后自动清理</p>",
            "<label><input type=\"checkbox\" id=\"selectAllTrashCheck\" aria-label=\"全选当前回收站列表\"",
            "<span id=\"trashSelectedInfo\" aria-live=\"polite\"",
            // Narrow screens: toolbar rows stack and table rows become grid cards.
            "#trashTableWrap tr { display: grid; grid-template-columns: 44px minmax(0, 1fr) auto;",
            "#trashTableWrap label { display: grid; place-items: center; width: 44px; height: 44px; cursor: pointer; }",
            ".trash-actions { width: 100%; display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); }",
        ] {
            assert!(html.contains(needle), "missing {needle}");
        }
        // The toolbar keeps its three groups, the hint line and no emoji icons.
        let start = html.find("class=\"trash-toolbar\"").expect("trash toolbar");
        let end = html[start..]
            .find("id=\"trashTableWrap\"")
            .map(|offset| start + offset)
            .expect("trash table wrap");
        let toolbar = &html[start..end];
        for needle in [
            "<div class=\"trash-tools\">",
            "<div class=\"trash-actions\">",
            "<div class=\"trash-query\">",
            "<svg class=\"tx-icon\" aria-hidden=\"true\" viewBox=\"0 0 24 24\"><use href=\"#tx-delete\"/></svg>",
            "<svg class=\"tx-icon\" aria-hidden=\"true\" viewBox=\"0 0 24 24\"><use href=\"#tx-retry\"/></svg>刷新",
            "<p>文件保留约 100 天后自动清理</p>",
        ] {
            assert!(toolbar.contains(needle), "toolbar missing {needle}");
        }
        for banned in ["♻️", "🗑️", "🧹", "🔄"] {
            assert!(!toolbar.contains(banned), "toolbar still contains {banned}");
        }
        // Rows: labelled checkbox, danger delete, no emoji action labels.
        let row = js_function(html, "buildTrashRowHtml");
        for needle in [
            "aria-label=\"选择 ${escapeHtml(item.fileName)}\"",
            "onclick=\"restoreSingleTrash(",
            "onclick=\"deleteSingleTrash(",
            "<button class=\"trash-danger\" onclick=\"deleteSingleTrash(",
        ] {
            assert!(row.contains(needle), "row missing {needle}");
        }
        for banned in ["♻️", "🗑️"] {
            assert!(!row.contains(banned), "row still contains {banned}");
        }
        // Batch buttons stay disabled until something is selected.
        let selection = js_function(html, "updateTrashSelectionUI");
        assert!(
            selection.contains("restoreBtn.disabled = (count === 0)"),
            "{selection}"
        );
        assert!(
            selection.contains("deleteBtn.disabled = (count === 0)"),
            "{selection}"
        );
        // Load failure keeps the retry entry inside the table body.
        let load = js_function(html, "loadTrashFiles");
        assert!(
            load.contains("<button onclick=\"loadTrashFiles()\">重试</button>"),
            "{load}"
        );
        // Original business entry points are unchanged.
        for needle in [
            "function batchRestoreTrash(",
            "function batchDeleteTrash(",
            "function confirmClearTrash(",
            "function handleTrashSearch(",
            "/api/trash?page=0&pageSize=200",
            "/api/trash/restore",
        ] {
            assert!(html.contains(needle), "missing {needle}");
        }
    }

    #[test]
    fn about_version_line_drops_author_credit_and_keeps_version_display() {
        let html = std::str::from_utf8(INDEX_HTML).expect("HTML is UTF-8");
        // The removed author credit sentence must not survive anywhere in the
        // active embedded page, and no dangling separator/punctuation remains.
        assert!(
            !html.contains("深度适配打造"),
            "author credit still present"
        );
        assert!(
            !html.contains("由 <strong>chaos</strong>"),
            "author credit still present"
        );
        assert!(
            !html.contains("</strong> · 由"),
            "dangling separator after the removed sentence"
        );
        assert!(
            !html.contains("当前运行版本: <strong id=\"aboutCurrentVersion\" style=\"color: var(--brand);\">v1.2.8</strong> ·"),
            "about version line still carries a trailing separator"
        );

        // The about row keeps its label and version slot, ending right after the
        // closing </strong> with no extra text or punctuation.
        let line = html
            .lines()
            .find(|line| line.contains(r#"id="aboutCurrentVersion""#))
            .expect("missing aboutCurrentVersion line");
        let trimmed = line.trim();
        assert_eq!(
            trimmed,
            "当前运行版本: <strong id=\"aboutCurrentVersion\" style=\"color: var(--brand);\">v1.2.8</strong>"
        );
        assert!(trimmed.starts_with("当前运行版本:"));
        assert!(trimmed.ends_with("</strong>"));
        assert_eq!(html.matches(r#"id="aboutCurrentVersion""#).count(), 1);

        // loadSettings still fills the embedded version from /api/settings, so
        // desktop and mobile about pages show the running version.
        let loader = js_function(html, "loadSettings");
        assert!(loader.contains(r#"const vEl = document.getElementById("aboutCurrentVersion");"#));
        assert!(loader.contains(r#"vEl.innerText = "v" + d.version;"#));
    }

    #[test]
    fn cloud_tasks_handle_large_files_live_empty_payloads_and_retryable_errors() {
        let html = std::str::from_utf8(INDEX_HTML).expect("HTML is UTF-8");

        // The offline view exposes an error banner with an explicit retry.
        assert!(html.contains(r#"id="offlineLoadError""#));
        assert!(html.contains(r#"id="offlineLoadErrorText""#));
        assert!(html.contains(r#"id="offlineLoadRetryBtn""#));
        assert!(html.contains(r#"onclick="loadCloudTasks({showToastOnError:true})""#));

        // Live 1.3.34 answer for an empty account: no `list`, only counts.
        let list_of = js_function(html, "offlineTaskListOf");
        assert!(list_of.contains("payload.list"), "{list_of}");
        assert!(list_of.contains("payload.tasks"), "{list_of}");
        assert!(list_of.contains("payload.statusCounts"), "{list_of}");
        let load = js_function(html, "loadCloudTasks");
        assert!(load.contains("offlineTaskListOf(json)"), "{load}");
        assert!(
            !load.contains("!Array.isArray(json.list)) return"),
            "missing list must not silently keep optimistic cards"
        );
        assert!(load.contains("_optimisticAt"), "{load}");
        assert!(load.contains("offlineLoadErrorState"), "{load}");
        assert!(load.contains("20000"), "{load}");

        // Status is authoritative; a placeholder fileId on a running task is
        // not completion, and huge sizes/speeds are normalized for display.
        let normalize = js_function(html, "normalizeOfflineTask");
        assert!(normalize.contains("offlineTaskNumber"), "{normalize}");
        assert!(normalize.contains("status === 2"), "{normalize}");
        let view = js_function(html, "offlineTaskView");
        assert!(view.contains("status === 2"), "{view}");
        assert!(view.contains("status === 5"), "{view}");
        assert!(view.contains("status === 4"), "{view}");
        assert!(!view.contains("!!normalized.fileId"), "{view}");
        let card = js_function(html, "buildOfflineTaskCardHtml");
        assert!(card.contains("offlineTaskView(t)"), "{card}");
        assert!(card.contains("部分完成"), "{card}");
        assert!(card.contains("未知大小"), "{card}");
        assert!(card.contains("escapeHtml(view.taskId)"), "{card}");
        let counts = js_function(html, "offlineTaskCounts");
        assert!(counts.contains("offlineTaskView(t)"), "{counts}");
        let clear = js_function(html, "clearOfflineTaskRecords");
        assert!(clear.contains("offlineTaskView(t).isFinished"), "{clear}");
    }

    #[test]
    fn d91_download_diagnostics_toggle_settings_ui_is_accessible_and_rolls_back() {
        let html = std::str::from_utf8(INDEX_HTML).unwrap();
        let tag = element_tag(html, "settingDownloadDiagnosticsInput");
        assert!(tag.contains(r#"type="checkbox""#), "{tag}");
        assert!(tag.contains(r#"role="switch""#), "{tag}");
        assert!(tag.contains(r#"aria-label="下载详情诊断日志""#), "{tag}");
        assert!(
            tag.contains(r#"aria-describedby="settingDownloadDiagnosticsHint""#),
            "{tag}"
        );
        assert!(
            tag.contains(r#"onchange="toggleDownloadDiagnostics(this)""#),
            "{tag}"
        );
        assert!(
            !tag.contains("checked"),
            "diagnostics must default off: {tag}"
        );
        assert!(html.contains("默认关闭"), "missing default-off copy");
        assert!(
            html.contains("不记录下载地址或凭据"),
            "missing redaction/privacy hint"
        );
        assert!(
            html.contains("flex-wrap: wrap;") && html.contains("min-width: 0; flex: 1 1 220px;"),
            "diagnostics row must wrap/contain on narrow screens"
        );
        let load = js_function(html, "loadSettings");
        assert!(load.contains("d.download_diagnostics_enabled"), "{load}");
        assert!(load.contains("settingDownloadDiagnosticsInput"), "{load}");
        let toggle = js_function(html, "toggleDownloadDiagnostics");
        assert!(
            toggle.contains("download_diagnostics_enabled"),
            "missing POST field: {toggle}"
        );
        assert!(toggle.contains("/api/settings"), "{toggle}");
        assert!(toggle.contains("downloadDiagnosticsBusy"), "{toggle}");
        assert!(toggle.contains("el.disabled = true"), "{toggle}");
        assert!(
            toggle.contains("el.checked = previous"),
            "missing rollback: {toggle}"
        );
        assert!(
            toggle.contains("downloadDiagnosticsEnabled = previous"),
            "{toggle}"
        );
        assert!(toggle.contains("finally"), "{toggle}");
    }
}
