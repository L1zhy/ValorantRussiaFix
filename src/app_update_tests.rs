use super::*;
use serde_json::json;
use std::fs;

const V: &str = "999.4.10";
const CDN: &str = "https://release-assets.githubusercontent.com/github-production-release-asset/1463112608/0123-abcd?sp=r&sig=test";

// Synthetic, non-runnable PE header. Tests never download a real executable.
fn payload() -> Vec<u8> {
    let mut bytes = vec![0; 1024];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60] = 128;
    bytes[128..134].copy_from_slice(b"PE\0\0\x64\x86");
    bytes[150] = 2;
    bytes[152..154].copy_from_slice(&[0x0b, 0x02]);
    bytes[220] = 2;
    bytes
}

fn metadata(binary: &[u8]) -> Value {
    json!({
        "id": 42, "tag_name": format!("v{V}"), "draft": false, "prerelease": false,
        "url": format!("{API}/42"), "html_url": format!("{RELEASES}/tag/v{V}"),
        "published_at": "2026-10-10T00:00:00Z",
        "assets": [{
            "name": "riot-fix.exe", "state":"uploaded", "id":111, "size": binary.len(),
            "url": format!("{API}/assets/111"), "browser_download_url": asset_url(V),
            "digest": format!("sha256:{:x}", Sha256::digest(binary)),
        }]
    })
}

fn candidate(doc: &Value) -> Release {
    parse(doc.to_string().as_bytes(), CURRENT).unwrap().unwrap()
}

fn mock<'a>(
    doc: &'a Value,
    data: &'a [u8],
) -> impl FnMut(&str, u64, &mut dyn Write) -> ResultOf<Response> + 'a {
    move |url, limit, sink| {
        if url == LATEST {
            assert_eq!(limit, MAX_JSON);
            sink.write_all(doc.to_string().as_bytes()).unwrap();
        } else {
            assert_eq!(url, asset_url(V));
            assert_eq!(limit, 1024);
            sink.write_all(data).unwrap();
        }
        Ok(Response::Complete)
    }
}

#[test]
fn numeric_versions_never_downgrade_or_accept_prereleases() {
    let raw = metadata(&payload()).to_string();
    assert!(parse(raw.as_bytes(), "999.4.9").unwrap().is_some());
    assert_eq!(parse(raw.as_bytes(), V), Ok(None));
    assert_eq!(parse(raw.as_bytes(), "999.5.0"), Ok(None));
    for malformed in [
        "",
        "0.1",
        "3.2.1.0",
        "03.2.1",
        "v1.2.3",
        "+2.3.4",
        "1.2.-1",
        "1..0",
        "1.2.3-rc",
        "1.2.3+build",
        "1.2.3\n",
        "4294967296.0.0",
    ] {
        assert!(version(malformed).is_err(), "{malformed}");
    }
}

#[test]
fn metadata_is_bounded_and_origin_pinned() {
    assert!(parse(&vec![b' '; MAX_JSON as usize + 1], CURRENT).is_err());
    assert!(parse(b"<html>not GitHub</html>", CURRENT).is_err());
    for (field, wrong) in [
        ("draft", json!(true)),
        ("prerelease", json!(true)),
        ("draft", Value::Null),
        (
            "url",
            json!("https://api.github.com/repos/example/fork/releases/42"),
        ),
        (
            "html_url",
            json!("https://github.com/L1zhy/Other/releases/tag/v999.4.10"),
        ),
        ("tag_name", json!("v999.4.10/test")),
        ("published_at", Value::Null),
    ] {
        let mut doc = metadata(&payload());
        doc[field] = wrong;
        assert_eq!(
            parse(doc.to_string().as_bytes(), CURRENT),
            Err(Failure::Metadata),
            "{field}"
        );
    }
    assert!(latest(&mut |_, _, _| Ok(Response::Redirect(LATEST.into()))).is_err());
}

#[test]
fn only_one_uploaded_size_bounded_asset_with_exact_digest_and_url() {
    for (field, wrong) in [
        ("name", json!("not-riot-fix.exe")),
        ("size", json!(0)),
        ("size", json!(MAX_BINARY + 1)),
        ("state", json!("open")),
        ("digest", Value::Null),
        ("digest", json!("sha256:0123")),
        ("digest", json!(format!("sha256:{}", "aж".repeat(21)))),
        ("url", json!(format!("{API}/assets/123"))),
        (
            "browser_download_url",
            json!(format!("{RELEASES}/download/v0.1.10/{EXE}")),
        ),
        (
            "browser_download_url",
            json!("https://github.com/wrong/repo/releases/download/v999.4.10/riot-fix.exe"),
        ),
    ] {
        let mut doc = metadata(&payload());
        doc["assets"][0][field] = wrong;
        assert_eq!(
            parse(doc.to_string().as_bytes(), CURRENT),
            Err(Failure::Metadata),
            "{field}"
        );
    }
    let mut doc = metadata(&payload());
    let copy = doc["assets"][0].clone();
    doc["assets"].as_array_mut().unwrap().push(copy);
    assert_eq!(
        parse(doc.to_string().as_bytes(), CURRENT),
        Err(Failure::Metadata)
    );
}

#[test]
fn redirects_restricted_to_the_repos_release_cdn() {
    assert!(github_cdn(CDN));
    for bad in [
        CDN.replace("https:", "http:"),
        CDN.replace(".com/", ".com.example/"),
        CDN.replace(".com/", ".com@example.com/"),
        CDN.replace("1463112608/", "123456/"),
        CDN.replace("0123-abcd", "../other"),
        CDN.replace("0123-abcd", "%2e%2e%2fother"),
        format!("{CDN}\n"),
        format!("{CDN}{}", "x".repeat(8192)),
    ] {
        assert!(!github_cdn(&bad));
    }
}

#[test]
fn stage_preserves_validated_bytes_despite_redirect_body_and_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let data = payload();
    let doc = metadata(&data);
    let release = candidate(&doc);
    let mut calls = 0;
    let mut request = |url: &str, limit: u64, sink: &mut dyn Write| {
        calls += 1;
        if url == LATEST {
            return mock(&doc, &data)(url, limit, sink);
        }
        if url == asset_url(V) {
            sink.write_all(b"redirect body").unwrap();
            return Ok(Response::Redirect(CDN.into()));
        }
        assert_eq!(url, CDN);
        sink.write_all(&data).unwrap();
        Ok(Response::Complete)
    };
    let path = stage(&release, dir.path(), &mut request, |p| {
        assert_eq!(p.extension().unwrap(), "part");
        assert_eq!(fs::read(p).unwrap(), data);
        Ok(())
    })
    .unwrap();
    assert_eq!(calls, 3);
    assert_eq!(path, dir.path().join(format!("riot-fix-{V}.exe")));
    assert_eq!(fs::read(&path).unwrap(), data);
    fs::write(&path, "don't replace me").unwrap();
    assert_eq!(
        stage(&release, dir.path(), &mut mock(&doc, &data), |_| Ok(())),
        Err(Failure::Exists)
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "don't replace me");
}

#[test]
fn changed_release_bad_redirect_or_repeat_redirect_never_saved() {
    let dir = tempfile::tempdir().unwrap();
    let data = payload();
    let doc = metadata(&data);
    let release = candidate(&doc);
    let mut other = doc.clone();
    other["assets"][0]["id"] = json!(112);
    other["assets"][0]["url"] = json!(format!("{API}/assets/112"));
    assert_eq!(
        stage(&release, dir.path(), &mut mock(&other, &data), |_| Ok(())),
        Err(Failure::Changed)
    );
    for redirect in ["https://example.com/data", CDN] {
        let mut calls = 0;
        let mut request = |url: &str, limit, sink: &mut dyn Write| {
            calls += 1;
            if url == LATEST {
                return mock(&doc, &data)(url, limit, sink);
            }
            Ok(Response::Redirect(redirect.to_owned()))
        };
        assert_eq!(
            stage(&release, dir.path(), &mut request, |_| Ok(())),
            Err(Failure::Metadata)
        );
        assert_eq!(calls, if redirect == CDN { 3 } else { 2 });
    }
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn bad_hash_truncation_wrong_pe_and_mark_failure_leave_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let data = payload();
    let doc = metadata(&data);
    let release = candidate(&doc);
    let mut corrupt = data.clone();
    corrupt[900] = 1;
    for bad in [&data[..1023], &corrupt] {
        assert_eq!(
            stage(&release, dir.path(), &mut mock(&doc, bad), |_| Ok(())),
            Err(Failure::Integrity)
        );
    }
    for i in [0, 62, 128, 132, 150, 152, 220] {
        let mut bad = data.clone();
        bad[i] ^= 1;
        if i == 150 {
            bad[i] = 0;
        }
        let doc = metadata(&bad);
        assert_eq!(
            stage(&candidate(&doc), dir.path(), &mut mock(&doc, &bad), |_| Ok(
                ()
            )),
            Err(Failure::Integrity)
        );
    }
    assert_eq!(
        stage(&release, dir.path(), &mut mock(&doc, &data), |_| Err(
            io::Error::other("no ADS")
        )),
        Err(Failure::Folder)
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[cfg(windows)]
#[test]
fn ntfs_download_retains_mark_of_the_web_after_rename() {
    let dir = tempfile::tempdir().unwrap();
    let data = payload();
    let doc = metadata(&data);
    let exe = stage(
        &candidate(&doc),
        dir.path(),
        &mut mock(&doc, &data),
        mark_internet,
    )
    .unwrap();
    let mut zone = exe.into_os_string();
    zone.push(":Zone.Identifier");
    assert!(fs::read_to_string(zone).unwrap().contains("ZoneId=3"));
}

#[cfg(windows)]
#[test]
fn rejects_unc_device_and_relative_folders_before_file_access() {
    for s in [
        r"\\example.invalid\share\downloads",
        r"\\?\C:\downloads",
        r"C:downloads",
        r"downloads",
        r"C:\",
        r"\downloads",
    ] {
        assert!(!local_folder(Path::new(s)), "{s}");
    }
}

#[test]
fn file_created_during_transfer_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let data = payload();
    let doc = metadata(&data);
    let path = dir.path().join(format!("riot-fix-{V}.exe"));
    let result = stage(&candidate(&doc), dir.path(), &mut mock(&doc, &data), |_| {
        fs::write(&path, "other file")
    });
    assert_eq!(result, Err(Failure::Exists));
    assert_eq!(fs::read_to_string(path).unwrap(), "other file");
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}
