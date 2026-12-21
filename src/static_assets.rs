// Assets extracted losslessly from legacy a422a06 responses:
// `HTML_PAGE` evaluated as a Python string literal and the exact bytes served
// for the local static routes. They are embedded so the Rust binary does not
// depend on Python source or runtime asset paths.

pub const INDEX_HTML: &[u8] = include_bytes!("../assets/web/index.html");
pub const QRCODE_JS: &[u8] = include_bytes!("../assets/web/qrcode.min.js");
pub const EMPTY_PNG: &[u8] = include_bytes!("../assets/web/empty.png");
pub const BRAND_SVG: &[u8] = include_bytes!("../assets/web/brand_guangya_txt.svg");
pub const BRAND_PNG: &[u8] = include_bytes!("../assets/web/brand_logo_text.png");
pub const ICON_256_PNG: &[u8] = include_bytes!("../assets/web/icon-256.png");
pub const FAVICON_ICO: &[u8] = include_bytes!("../assets/web/favicon.ico");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{Sha256, hex_encode};

    fn sha(bytes: &[u8]) -> String {
        hex_encode(&Sha256::digest(bytes))
    }

    #[test]
    fn embedded_assets_match_legacy_actual_responses() {
        assert_eq!(INDEX_HTML.len(), 440_964);
        assert_eq!(
            sha(INDEX_HTML),
            "52646c82eae8df44689beeddce8e2272da63f750309d02029eb0b91fde9ef33b"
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
        assert_eq!(ICON_256_PNG.len(), 22_086);
        assert_eq!(
            sha(ICON_256_PNG),
            "86208e7c1b3749c3c0c2c7f10d8f69cf5c44d36bcc2adff649710debd9d60595"
        );
        assert_eq!(FAVICON_ICO.len(), 41_962);
        assert_eq!(
            sha(FAVICON_ICO),
            "e05d4aaa5f6d66bbcaadb998aba61089eb4336681298327492d26205f3db4b15"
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
}
