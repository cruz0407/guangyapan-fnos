pub mod cloud;
pub mod download;
pub mod hash;
pub mod host_env;
pub mod local_admin;
pub mod strm;
pub mod upload;

// Preserve the existing guangyapan_hash crate-root hash API while exposing the
// C7 download module from the same library.
pub use hash::*;

#[cfg(test)]
mod wiring_tests {
    #[test]
    fn strm_and_local_admin_modules_are_exposed_by_library_host() {
        assert_eq!(crate::strm::sanitize_fs_name("a/b"), "a_b");
        assert!(!crate::strm::is_within_root(
            "/vol1/1000/strm",
            "/vol1/1000/strm/../outside"
        ));
        assert!(
            crate::strm::checked_child_dir("/vol1/1000/strm", "/vol1/1000/strm", "..").is_err()
        );
        assert_eq!(crate::local_admin::sanitize_fs_name("a/b"), "a_b");
    }
}
