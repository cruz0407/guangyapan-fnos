use super::*;

// ---------------------------------------------------------------------------
// Legacy vectors (a422a06 guangyapan/web_server.py, isolated Python 3.12)
// ---------------------------------------------------------------------------

#[test]
fn sanitize_fs_name_matches_legacy_vectors() {
    let cases: &[(&str, &str)] = &[
        ("", "unnamed"),
        ("   ", "unnamed"),
        ("a/b\\c:d\0e", "a_b_c_d_e"),
        (" .. ", ".."),
        ("..", ".."),
        (".", "."),
        ("foo", "foo"),
        (".hidden", ".hidden"),
        ("a*?\"<>|", "a*?\"<>|"),
        ("CON", "CON"),
        ("  x  ", "x"),
        ("\t\nx\r", "x"),
        ("保险箱", "保险箱"),
        ("a\u{3000}b", "a\u{3000}b"),
        ("\u{a0}x\u{a0}", "x"),
        ("\u{1c}foo\u{1f}", "foo"),
        ("\u{200b}x\u{200b}", "\u{200b}x\u{200b}"),
        ("\u{0}x\u{0}", "_x_"),
        ("剧集:2024/第一季", "剧集_2024_第一季"),
        ("😀 film.mp4", "😀 film.mp4"),
    ];
    for (input, expected) in cases {
        assert_eq!(sanitize_fs_name(input), *expected, "input={input:?}");
    }
}

#[test]
fn sanitize_cloud_folder_name_matches_legacy_vectors() {
    let cases: &[(&str, String)] = &[
        ("", "云添加任务".to_string()),
        ("  ", "云添加任务".to_string()),
        ("...", "云添加任务".to_string()),
        ("  a/b:c  ", "a_b_c".to_string()),
        ("..foo..", "foo".to_string()),
        ("a\0b", "a\0b".to_string()),
        ("a\r\nb\tc", "a_b_c".to_string()),
        ("a.b ", "a.b".to_string()),
        ("a//b::c\r\nd", "a_b_c_d".to_string()),
        (
            "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
            "x".repeat(120),
        ),
        (&"😀".repeat(130), "😀".repeat(120)),
    ];
    for (input, expected) in cases {
        assert_eq!(
            sanitize_cloud_folder_name(input),
            *expected,
            "input={input:?}"
        );
    }
}

#[test]
fn ignored_entries_match_legacy_vectors() {
    let ignored = [
        "",
        " @eaDir ",
        "Thumbs.db",
        "desktop.ini",
        ".git",
        ".svn",
        ".hg",
        "__MACOSX",
        "._foo",
        ".upload_tmp_x",
        ".stversions",
        ".debris",
        "\u{3000}@eaDir\u{3000}",
    ];
    for name in ignored {
        assert!(is_ignored_entry(name), "expected ignored: {name:?}");
    }
    let kept = [" ", "foo", "..", ".", "@eaDir2", ".hidden", "保险箱"];
    for name in kept {
        assert!(!is_ignored_entry(name), "expected kept: {name:?}");
    }
    assert!(is_skipped_cloud_folder("保险箱"));
    assert!(!is_skipped_cloud_folder("保险箱2"));
    assert!(is_folder_res_type(2));
    assert!(!is_folder_res_type(1));
}

#[test]
fn split_and_lower_extension_match_posix_legacy() {
    let cases: &[(&str, (&str, &str), &str)] = &[
        ("movie.mp4", ("movie", ".mp4"), "mp4"),
        ("Movie.MP4", ("Movie", ".MP4"), "mp4"),
        ("a.tar.gz", ("a.tar", ".gz"), "gz"),
        ("...mp4", ("...mp4", ""), "mp4"),
        ("..mp4", ("..mp4", ""), "mp4"),
        (".hidden", (".hidden", ""), "hidden"),
        ("a.", ("a", "."), ""),
        ("a..b", ("a.", ".b"), "b"),
        (".mp4", (".mp4", ""), "mp4"),
        ("a...", ("a..", "."), ""),
        ("无后缀", ("无后缀", ""), ""),
        ("dir/.hidden", ("dir/.hidden", ""), "hidden"),
        ("dir/.hidden.mkv", ("dir/.hidden", ".mkv"), "mkv"),
        ("a/b.", ("a/b", "."), ""),
        ("", ("", ""), ""),
    ];
    for (name, expected_split, expected_ext) in cases {
        assert_eq!(split_extension(name), *expected_split, "name={name:?}");
        assert_eq!(lower_extension(name), *expected_ext, "name={name:?}");
    }
}

#[test]
fn classify_strm_entry_matches_legacy_dispatch() {
    // Video extensions always generate .strm regardless of size/caps.
    assert_eq!(
        classify_strm_entry("A.MP4", 0, false, false),
        StrmEntryKind::Video
    );
    assert_eq!(
        classify_strm_entry("  B.MKV  ", i64::MAX, false, false),
        StrmEntryKind::Video
    );
    for ext in STRM_VIDEO_EXTS {
        let name = format!("movie.{ext}");
        assert_eq!(
            classify_strm_entry(&name, 0, false, false),
            StrmEntryKind::Video,
            "{name}"
        );
    }

    // Subtitle cap is inclusive at 30 MiB and requires download_subtitles.
    assert_eq!(SUBTITLE_MAX_BYTES, 30 * 1024 * 1024);
    assert_eq!(METADATA_MAX_BYTES, 20 * 1024 * 1024);
    assert_eq!(
        classify_strm_entry("sub.srt", 30 * 1024 * 1024, true, false),
        StrmEntryKind::Subtitle
    );
    assert_eq!(
        classify_strm_entry("sub.srt", 30 * 1024 * 1024 + 1, true, false),
        StrmEntryKind::Ignore
    );
    assert_eq!(
        classify_strm_entry("sub.srt", 10, false, true),
        StrmEntryKind::Ignore
    );
    assert_eq!(
        classify_strm_entry("sub.srt", -1, true, false),
        StrmEntryKind::Subtitle
    );

    // Metadata cap is inclusive at 20 MiB and requires download_metadata.
    assert_eq!(
        classify_strm_entry("poster.jpg", 20 * 1024 * 1024, false, true),
        StrmEntryKind::Metadata
    );
    assert_eq!(
        classify_strm_entry("poster.jpg", 20 * 1024 * 1024 + 1, false, true),
        StrmEntryKind::Ignore
    );
    assert_eq!(
        classify_strm_entry("poster.jpg", 5, true, false),
        StrmEntryKind::Ignore
    );

    // Subtitle branch is checked before metadata; video before both.
    assert_eq!(
        classify_strm_entry("movie.mp4", 0, true, true),
        StrmEntryKind::Video
    );
    assert_eq!(
        classify_strm_entry("notes.nfo", 0, false, false),
        StrmEntryKind::Ignore
    );
    assert_eq!(
        classify_strm_entry("already.strm", 0, true, true),
        StrmEntryKind::Ignore
    );
    assert!(is_strm_file_name("x.strm"));
    assert!(is_strm_file_name("X.STRM"));
    assert!(!is_strm_file_name("x.strm.bak"));
}

#[test]
fn output_dir_helpers_match_legacy() {
    assert_eq!(slashify("C:\\a\\b"), "C:/a/b");
    assert_eq!(
        default_output_dir("/vol1/1000/下载"),
        "/vol1/1000/下载/STRM影视库"
    );
    assert_eq!(
        default_output_dir("/vol1/1000/下载/"),
        "/vol1/1000/下载/STRM影视库"
    );
    assert_eq!(default_output_dir(""), "STRM影视库");
    assert_eq!(default_output_dir("/"), "/STRM影视库");
    assert_eq!(default_output_dir("C:\\x"), "C:/x/STRM影视库"); // posix join + slashify

    assert_eq!(
        resolve_config_output_dir(None, "/vol1/dl"),
        "/vol1/dl/STRM影视库"
    );
    assert_eq!(
        resolve_config_output_dir(Some(""), "/vol1/dl"),
        "/vol1/dl/STRM影视库"
    );
    assert_eq!(
        resolve_config_output_dir(Some("D:\\strm"), "/vol1/dl"),
        "D:/strm"
    );

    assert_eq!(
        normalize_output_dir("  /vol1/1000/strm/\\\\  "),
        "/vol1/1000/strm"
    );
    assert_eq!(normalize_output_dir("/vol1/a\\b//"), "/vol1/a/b");
    assert_eq!(normalize_task_output_dir("/vol1/a/\\"), "/vol1/a");
    assert_eq!(normalize_task_output_dir(" /vol1/a/ "), " /vol1/a/ ");
    assert_eq!(normalize_task_output_dir(" /vol1/a/"), " /vol1/a");
    // Legacy rstrip("/\\") before replace turns "/" into "".
    assert_eq!(normalize_task_output_dir("/"), "");
}

#[test]
fn relative_and_local_path_mapping_matches_legacy() {
    assert_eq!(initial_rel_display(None), "全部文件");
    assert_eq!(initial_rel_display(Some("")), "全部文件");
    assert_eq!(initial_rel_display(Some(" ")), " ");
    assert_eq!(initial_rel_display(Some("/电影/华语")), "/电影/华语");

    assert_eq!(next_rel_display("全部文件", "电影"), "全部文件/电影");
    assert_eq!(next_rel_display("", "电影"), "电影");
    assert_eq!(
        next_rel_display("全部文件/电影", " 2024 "),
        "全部文件/电影/ 2024 "
    );

    assert_eq!(
        next_local_dir("/vol1/1000/STRM我", "剧集:2024/第一季"),
        "/vol1/1000/STRM我/剧集_2024_第一季"
    );
    assert_eq!(next_local_dir("/vol1/1000/strm/", "A"), "/vol1/1000/strm/A");
    assert_eq!(next_local_dir("", "A"), "A");
    // Legacy did not reject "." / ".."; guarded helpers below do.
    assert_eq!(
        next_local_dir("/vol1/1000/strm", ".."),
        "/vol1/1000/strm/.."
    );
    assert_eq!(next_local_dir("/vol1/1000/strm", "."), "/vol1/1000/strm/.");

    assert_eq!(
        resolve_start_local_dir("/vol1/1000/strm", false, "/网盘/电影"),
        "/vol1/1000/strm"
    );
    assert_eq!(
        resolve_start_local_dir("/vol1/1000/strm", true, "/网盘/电影"),
        "/vol1/1000/strm/电影"
    );
    assert_eq!(
        resolve_start_local_dir("/vol1/1000/strm", true, "全部文件"),
        "/vol1/1000/strm"
    );
    assert_eq!(
        resolve_start_local_dir("/vol1/1000/strm", true, "/网盘/电影/"),
        "/vol1/1000/strm"
    );
    assert_eq!(
        resolve_start_local_dir("/vol1/1000/strm", true, " 电影 "),
        "/vol1/1000/strm/电影"
    );
    assert_eq!(
        resolve_start_local_dir("/vol1/1000/strm", true, "A/剧集:1/"),
        "/vol1/1000/strm"
    );
    assert_eq!(
        resolve_start_local_dir("/vol1/1000/strm", true, "A/剧集:1"),
        "/vol1/1000/strm/剧集_1"
    );
}

#[test]
fn normpath_and_path_keys_match_posix_legacy() {
    let cases: &[(&str, &str)] = &[
        ("", "."),
        (".", "."),
        ("/", "/"),
        ("//", "//"),
        ("///", "/"),
        ("/a/b/../c", "/a/c"),
        ("//a//b/./c/", "//a/b/c"),
        ("a/../../b", "../b"),
        ("../../a", "../../a"),
        ("/../a", "/a"),
        ("/vol1/1000/下载/STRM影视库/", "/vol1/1000/下载/STRM影视库"),
        ("./a//b", "a/b"),
        ("C:/x/../y", "C:/y"),
        ("C:\\x\\..\\y", "C:\\x\\..\\y"),
        ("///a", "/a"),
    ];
    for (input, expected) in cases {
        assert_eq!(lexical_normpath(input), *expected, "input={input:?}");
        assert_eq!(
            normalize_path_key(input, false),
            *expected,
            "input={input:?}"
        );
    }
    assert_eq!(
        normalize_path_key("/Vol1/1000/A.STRM", true),
        "/vol1/1000/a.strm"
    );
    assert_eq!(
        normalize_path_key("/Vol1/1000/A.STRM", false),
        "/Vol1/1000/A.STRM"
    );
}

#[test]
fn validate_strm_output_dir_matches_legacy_guard() {
    // Accepted on the legacy NAS (isdir is checked by the caller afterwards).
    assert_eq!(
        validate_strm_output_dir("/vol1/1000/strm"),
        Ok("/vol1/1000/strm".to_string())
    );
    assert_eq!(
        validate_strm_output_dir("  /vol1/1000/strm/  "),
        Ok("/vol1/1000/strm".to_string())
    );
    assert_eq!(
        validate_strm_output_dir("/vol01/1/a"),
        Ok("/vol01/1/a".to_string())
    );
    assert_eq!(
        validate_strm_output_dir("/vol1/1000/a/../b"),
        Ok("/vol1/1000/b".to_string())
    );
    assert_eq!(
        validate_strm_output_dir("//vol2//1000//a"),
        Ok("//vol2/1000/a".to_string())
    );
    // Backslash is converted after abspath; posix abspath leaves it in place.
    assert_eq!(
        validate_strm_output_dir("/vol1\\1000\\a"),
        Ok("/vol1/1000/a".to_string())
    );
    // Legacy str.isdigit() accepts Unicode decimal digits.
    assert_eq!(
        validate_strm_output_dir("/vol١/1000/a"),
        Ok("/vol١/1000/a".to_string())
    );

    assert_eq!(validate_strm_output_dir(""), Err(StrmError::EmptyOutputDir));
    assert_eq!(
        validate_strm_output_dir("   "),
        Err(StrmError::EmptyOutputDir)
    );
    let rejected = [
        "/vol1/1000",
        "/vol1",
        "/volume1/1000/a",
        "/Vol1/1000/a",
        "/vol/1000/a",
        "/vol1/1000/..",
        "/vol1/1/a/../..",
        "vol1/1000/a",
        "\\vol1\\1000\\a",
        "/tmp/vol1/1000/a",
    ];
    for path in rejected {
        match validate_strm_output_dir(path) {
            Err(StrmError::NotStorageVolume(_)) => {}
            other => panic!("expected NotStorageVolume for {path:?}, got {other:?}"),
        }
    }
}

#[test]
fn within_root_and_guarded_path_helpers() {
    assert!(is_within_root("/vol1/1000/strm", "/vol1/1000/strm"));
    assert!(is_within_root("/vol1/1000/strm", "/vol1/1000/strm/a.strm"));
    assert!(!is_within_root(
        "/vol1/1000/strm",
        "/vol1/1000/strm2/a.strm"
    ));
    assert!(!is_within_root(
        "/vol1/1000/strm",
        "/vol1/1000/strm/../other"
    ));
    assert!(is_within_root("/", "/a/b"));
    assert!(!is_within_root("/", "a/b"));

    let root = "/vol1/1000/strm";
    assert_eq!(
        checked_local_component("A:B.mp4"),
        Ok("A_B.mp4".to_string())
    );
    assert_eq!(
        checked_local_component(" .. "),
        Err(StrmError::IllegalPathComponent(" .. ".to_string()))
    );
    assert_eq!(
        checked_local_component("."),
        Err(StrmError::IllegalPathComponent(".".to_string()))
    );
    assert_eq!(
        checked_local_join(root, ".."),
        Err(StrmError::IllegalPathComponent("..".to_string()))
    );
    assert_eq!(
        checked_local_join(root, "电影"),
        Ok("/vol1/1000/strm/电影".to_string())
    );
    assert_eq!(
        checked_local_join("", "电影"),
        Err(StrmError::EmptyOutputDir)
    );
    assert_eq!(
        checked_child_dir(root, "/vol1/1000/strm/电影", ".."),
        Err(StrmError::IllegalPathComponent("..".to_string()))
    );
    assert_eq!(
        checked_child_dir(root, "/vol1/1000/strm/电影", "2024"),
        Ok("/vol1/1000/strm/电影/2024".to_string())
    );
    assert!(matches!(
        checked_child_dir(root, "/vol1/1000/other", "2024"),
        Err(StrmError::EscapesOutputRoot { .. })
    ));
    assert_eq!(
        checked_start_local_dir(root, true, "/网盘/电影"),
        Ok("/vol1/1000/strm/电影".to_string())
    );
    assert_eq!(
        checked_start_local_dir(root, true, "/网盘/.."),
        Err(StrmError::IllegalPathComponent("..".to_string()))
    );
    assert_eq!(
        checked_start_local_dir("", true, "/网盘/电影"),
        Err(StrmError::EmptyOutputDir)
    );
}

#[test]
fn url_encoding_and_stream_url_match_legacy() {
    let encoded: &[(&str, &str)] = &[
        ("file 1.mp4", "file%201.mp4"),
        ("a/b?c=1&d", "a%2Fb%3Fc%3D1%26d"),
        ("中文.mkv", "%E4%B8%AD%E6%96%87.mkv"),
        ("a~b_c-d.e", "a~b_c-d.e"),
        ("100%", "100%25"),
        ("!*'()", "%21%2A%27%28%29"),
        ("", ""),
    ];
    for (input, expected) in encoded {
        assert_eq!(percent_encode_url_component(input), *expected, "{input:?}");
    }
    let decoded: &[(&str, &str)] = &[
        ("%E4%B8%AD%E6%96%87.mkv", "中文.mkv"),
        ("a+b", "a+b"),
        ("%ZZ", "%ZZ"),
        ("%2F", "/"),
        ("%E4%B8", "\u{fffd}"),
        ("%", "%"),
        ("%2", "%2"),
        ("%2520", "%20"),
        ("a%2fb", "a/b"),
    ];
    for (input, expected) in decoded {
        assert_eq!(percent_decode_url_component(input), *expected, "{input:?}");
    }

    assert_eq!(
        normalize_base_url("http://1.2.3.4:8998///"),
        "http://1.2.3.4:8998"
    );
    assert_eq!(default_base_url("10.0.0.5"), "http://10.0.0.5:8998");
    assert_eq!(default_base_url(""), "http://127.0.0.1:8998");
    assert_eq!(resolve_base_url(None, "10.0.0.5"), "http://10.0.0.5:8998");
    assert_eq!(
        resolve_base_url(Some(""), "10.0.0.5"),
        "http://10.0.0.5:8998"
    );
    assert_eq!(
        resolve_base_url(Some("http://nas:8998/"), "10.0.0.5"),
        "http://nas:8998"
    );
    assert_eq!(resolve_base_url(Some(" "), "10.0.0.5"), " ");

    assert_eq!(
        build_stream_url("http://10.0.0.5:8998/", "f1", "Movie 1.MP4", false),
        "http://10.0.0.5:8998/strm/f1/Movie%201.MP4"
    );
    assert_eq!(
        build_stream_url("http://10.0.0.5:8998", "中文 id", "电影/一.mp4", true),
        "http://10.0.0.5:8998/strm/%E4%B8%AD%E6%96%87%20id/%E7%94%B5%E5%BD%B1%2F%E4%B8%80.mp4?proxy=1"
    );
    assert_eq!(
        strm_content("http://x/strm/f/a.mp4"),
        "http://x/strm/f/a.mp4\n"
    );
}

#[test]
fn stream_request_parsing_matches_legacy() {
    assert_eq!(
        file_id_from_strm_request("/strm/f1/Movie.mp4", None),
        Ok("f1".to_string())
    );
    assert_eq!(
        file_id_from_strm_request("/strm/abc%20def/name", Some("q")),
        Ok("abc def".to_string())
    );
    assert_eq!(
        file_id_from_strm_request("/strm/%E4%B8%AD/x", None),
        Ok("中".to_string())
    );
    // "/strm//x" -> split[2] is empty -> falls back to query fileId.
    assert_eq!(
        file_id_from_strm_request("/strm//x", Some(" q1 ")),
        Ok("q1".to_string())
    );
    assert_eq!(
        file_id_from_strm_request("/api/strm/stream", Some(" q2 ")),
        Ok("q2".to_string())
    );
    assert_eq!(
        file_id_from_strm_request("/strm", Some("q3")),
        Ok("q3".to_string())
    );
    assert_eq!(
        file_id_from_strm_request("/strm/", None),
        Err(StrmError::MissingFileId)
    );
    assert_eq!(
        file_id_from_strm_request("/api/strm/stream", None),
        Err(StrmError::MissingFileId)
    );
    assert!(resolve_use_proxy(Some("1"), false));
    assert!(resolve_use_proxy(Some("true"), false));
    assert!(resolve_use_proxy(None, true));
    assert!(!resolve_use_proxy(Some("TRUE"), false));
    assert!(!resolve_use_proxy(Some("0"), false));
}

#[test]
fn write_decision_matches_legacy() {
    let url = "http://nas:8998/strm/f/a.mp4";
    assert_eq!(decide_strm_write(None, url, true), StrmWriteAction::Created);
    assert_eq!(
        decide_strm_write(Some("http://nas:8998/strm/f/a.mp4\n"), url, true),
        StrmWriteAction::Skipped
    );
    assert_eq!(
        decide_strm_write(
            Some("  http://nas:8998/strm/f/a.mp4\u{3000}\r\n"),
            url,
            false
        ),
        StrmWriteAction::Skipped
    );
    assert_eq!(
        decide_strm_write(Some("http://old"), url, true),
        StrmWriteAction::Updated
    );
    assert_eq!(
        decide_strm_write(Some("http://old"), url, false),
        StrmWriteAction::Skipped
    );
    assert_eq!(
        decide_strm_write(Some(""), url, true),
        StrmWriteAction::Updated
    );
    assert_eq!(
        decide_strm_write(Some(""), url, false),
        StrmWriteAction::Skipped
    );
}

#[test]
fn planner_matches_legacy_same_directory_collision_rule() {
    let dir = "/vol1/1000/strm/电影";
    let base = "http://nas:8998";
    let mut planner = StrmPathPlanner::new();

    let first = planner.plan(dir, "A.mp4", "f1", base, false);
    assert_eq!(first.safe_name, "A.mp4");
    assert_eq!(first.strm_name, "A.strm");
    assert_eq!(first.strm_path, "/vol1/1000/strm/电影/A.strm");
    assert_eq!(first.path_key, first.strm_path);
    assert_eq!(first.stream_url, "http://nas:8998/strm/f1/A.mp4");

    let second = planner.plan(dir, "A.mkv", "f2", base, false);
    assert_eq!(second.strm_name, "A_mkv.strm");
    assert_eq!(second.strm_path, "/vol1/1000/strm/电影/A_mkv.strm");
    assert_eq!(second.path_key, second.strm_path);

    // Same-stem file without an extension uses the "alt" tag.
    let third = planner.plan(dir, "A", "f3", base, false);
    assert_eq!(third.strm_name, "A_alt.strm");

    // Sanitised filename drives splitext/extension tag; URL keeps raw name.
    let colon = planner.plan(dir, "A:B.MP4", "f4", base, true);
    assert_eq!(colon.safe_name, "A_B.MP4");
    assert_eq!(colon.strm_name, "A_B.strm");
    assert_eq!(
        colon.stream_url,
        "http://nas:8998/strm/f4/A%3AB.MP4?proxy=1"
    );
}

#[test]
fn planner_reproduces_legacy_third_file_overwrite_quirk() {
    let dir = "/vol1/1000/strm";
    let base = "http://nas:8998";
    let mut planner = StrmPathPlanner::new();
    let p1 = planner.plan(dir, "Dup.mkv", "g1", base, false);
    let p2 = planner.plan(dir, "Dup.MKV", "g2", base, false);
    let p3 = planner.plan(dir, "Dup.Mkv", "g3", base, false);

    assert_eq!(p1.strm_name, "Dup.strm");
    assert_eq!(p2.strm_name, "Dup_mkv.strm");
    // Legacy only retries once, so the third file reuses Dup_mkv.strm and
    // overwrites the owner entry.
    assert_eq!(p3.strm_name, "Dup_mkv.strm");
    assert_eq!(p3.strm_path, p2.strm_path);
    assert_eq!(
        planner.owners().get(&p3.path_key).map(String::as_str),
        Some("g3")
    );
    assert_eq!(planner.expected_keys().len(), 2);
    assert!(planner.is_expected("/vol1/1000/strm/Dup.strm"));
    assert!(planner.is_expected("/vol1/1000/strm/Dup_mkv.strm"));
    assert!(!planner.is_expected("/vol1/1000/strm/orphan.strm"));
    // Fresh planner treats the same file id as non-conflicting.
    let mut same = StrmPathPlanner::new();
    let a = same.plan(dir, "A.mp4", "same", base, false);
    let b = same.plan(dir, "A.mkv", "same", base, false);
    assert_eq!(a.strm_name, "A.strm");
    assert_eq!(b.strm_name, "A.strm");
}

#[test]
fn planner_supports_windows_case_folding_keys() {
    let dir = "C:/Output/STRM";
    let base = "http://nas:8998";
    let mut posix = StrmPathPlanner::new();
    let p1 = posix.plan(dir, "Movie.mp4", "1", base, false);
    let p2 = posix.plan(dir, "movie.mkv", "2", base, false);
    assert_eq!(p1.strm_name, "Movie.strm");
    assert_eq!(p2.strm_name, "movie.strm");

    let mut windows = StrmPathPlanner::with_case_insensitive_keys(true);
    let w1 = windows.plan(dir, "Movie.mp4", "1", base, false);
    let w2 = windows.plan(dir, "movie.mkv", "2", base, false);
    assert_eq!(w1.path_key, "c:/output/strm/movie.strm");
    assert_eq!(w2.strm_name, "movie_mkv.strm");
    assert!(windows.is_expected("c:\\OUTPUT\\strm\\MOVIE.STRM"));
}

#[test]
fn sanitized_names_and_guarded_mapping_stay_inside_output_root() {
    // Legacy path mapping for a folder literally named ".." escapes the root:
    let legacy_escape = next_local_dir("/vol1/1000/strm", "..");
    assert_eq!(legacy_escape, "/vol1/1000/strm/..");
    assert!(!is_within_root("/vol1/1000/strm", &legacy_escape));

    // Guarded mapping rejects it and keeps normal names identical to legacy.
    assert!(matches!(
        checked_child_dir("/vol1/1000/strm", "/vol1/1000/strm/电影", ".."),
        Err(StrmError::IllegalPathComponent(_))
    ));
    assert_eq!(
        checked_child_dir("/vol1/1000/strm", "/vol1/1000/strm", "剧集:2024/第一季"),
        Ok("/vol1/1000/strm/剧集_2024_第一季".to_string())
    );
    assert_eq!(
        checked_local_join("/vol1/1000/strm", "海报.jpg"),
        Ok("/vol1/1000/strm/海报.jpg".to_string())
    );
}
