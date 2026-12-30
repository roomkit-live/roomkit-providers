use super::*;
use std::{collections::BTreeMap, io::Write};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

fn sha256(content: &[u8]) -> String {
    hex(&Sha256::digest(content))
}

/// A server of one file, and a client that may use plain HTTP.
async fn serving(status: &'static str, content: Vec<u8>) -> (reqwest::Client, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = [0; 2048];
            let _ = socket.read(&mut request).await.unwrap();
            let length = content.len();
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(&content).await.unwrap();
        }
    });
    let tls = roomkit_providers_http::tls_config().unwrap();
    let http = reqwest::Client::builder().tls_backend_preconfigured(tls);
    (http.no_proxy().build().unwrap(), url)
}

#[tokio::test]
async fn a_file_is_kept_only_if_it_is_the_pinned_one() {
    let directory = tempfile::tempdir().unwrap();
    let dest = directory.path().join("model.onnx");
    let (http, url) = serving("200 OK", b"weights".to_vec()).await;
    fetch(&http, &url, &sha256(b"weights"), &dest)
        .await
        .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), b"weights");
    let other = fetch(&http, &url, &sha256(b"others"), &dest).await;
    assert!(
        other
            .unwrap_err()
            .to_string()
            .contains("does not match the pinned")
    );

    let (http, url) = serving("404 Not Found", Vec::new()).await;
    let signed = format!("{url}?ticket=private-value");
    let missing = fetch(&http, &signed, &sha256(b""), &dest)
        .await
        .unwrap_err();
    assert!(missing.to_string().contains("404"), "{missing}");
    assert!(missing.to_string().contains("model.onnx"));
    assert!(!missing.to_string().contains("private-value"));
}

#[tokio::test]
async fn a_plain_http_address_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let (_, url) = serving("200 OK", b"weights".to_vec()).await;
    let dest = directory.path().join("model.onnx");
    let http = client().unwrap();
    assert!(
        fetch(&http, &url, &sha256(b"weights"), &dest)
            .await
            .is_err()
    );
    assert!(!dest.exists());
}

#[tokio::test]
async fn an_archive_is_extracted_inside_its_directory_and_removed() {
    let directory = tempfile::tempdir().unwrap();
    let (archive, dest) = (
        directory.path().join("m.tar.bz2"),
        directory.path().join("model"),
    );
    fs::create_dir(&dest).unwrap();
    let mut tar = tar::Builder::new(Vec::new());
    for name in ["export/tokens.txt", "xx/escaped.txt"] {
        let mut header = tar::Header::new_gnu();
        header.set_size(5);
        header.set_mode(0o644);
        header.set_path(name).unwrap();
        if name.starts_with("xx") {
            // `set_path` refuses what a hostile archive would hold.
            header.as_old_mut().name[..2].copy_from_slice(b"..");
        }
        header.set_cksum();
        tar.append(&header, &b"hello"[..]).unwrap();
    }
    let mut packed = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    packed.write_all(&tar.into_inner().unwrap()).unwrap();
    fs::write(&archive, packed.finish().unwrap()).unwrap();
    extract(archive.clone(), dest.clone()).await.unwrap();
    assert_eq!(fs::read(dest.join("export/tokens.txt")).unwrap(), b"hello");
    assert!(!directory.path().join("escaped.txt").exists());
    assert!(!archive.exists());

    fs::write(&archive, b"not an archive").unwrap();
    assert!(extract(archive, dest).await.is_err());
}

#[tokio::test]
async fn a_file_compressed_alone_is_decompressed_under_its_own_name() {
    let file = ModelFile::new("https://host/fr-de.tzf.gz?download=1", "a".repeat(64)).unwrap();
    assert_eq!(file.decompressed(), Some("fr-de.tzf"));
    let plain = ModelFile::new("https://host/model.onnx", "a".repeat(64)).unwrap();
    assert_eq!(plain.decompressed(), None);

    let directory = tempfile::tempdir().unwrap();
    let packed = directory.path().join(file.name());
    let dest = directory.path().join("fr-de.tzf");
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(b"weights").unwrap();
    fs::write(&packed, gzip.finish().unwrap()).unwrap();
    decompress(packed.clone(), dest.clone()).await.unwrap();
    assert_eq!(fs::read(&dest).unwrap(), b"weights");
    assert!(!packed.exists());

    fs::write(&packed, b"not compressed").unwrap();
    assert!(decompress(packed, dest).await.is_err());
}

#[tokio::test]
async fn a_model_replaces_an_older_one_and_a_failure_leaves_it_in_place() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("tiny");
    let model = |sha256: String| LocalModel {
        name: "tiny".into(),
        kind: "smart-turn".into(),
        description: String::new(),
        size_mb: 1,
        files: vec![ModelFile {
            url: String::new(),
            sha256,
        }],
        paths: BTreeMap::new(),
        settings: serde_json::Map::new(),
        voices: Vec::new(),
    };
    let (http, url) = serving("200 OK", b"new".to_vec()).await;
    let at = |mut model: LocalModel| {
        model.files[0].url.clone_from(&url);
        model
    };
    fs::create_dir(&target).unwrap();
    fs::write(target.join("old"), "old").unwrap();

    let refused = at(model(sha256(b"other")));
    assert!(install(&http, &target, &refused).await.is_err());
    assert!(target.join("old").exists());

    let wanted = at(model(sha256(b"new")));
    install(&http, &target, &wanted).await.unwrap();
    assert!(is_installed(&target, &wanted) && !target.join("old").exists());
    assert_eq!(fs::read(target.join("file")).unwrap(), b"new");
    // Installed by another process meanwhile: kept.
    install(&http, &target, &wanted).await.unwrap();
    // Nothing is left beside the model.
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
}
