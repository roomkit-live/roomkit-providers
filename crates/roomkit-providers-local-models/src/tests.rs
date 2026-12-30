use super::*;

fn model(name: &str) -> &'static LocalModel {
    find_local_model(name, None).unwrap()
}

#[test]
fn every_model_of_the_catalogue_is_one_a_provider_can_be_given() {
    let models = list_local_models(None).unwrap();
    assert!(models.len() >= 24);
    let names: std::collections::BTreeSet<_> = models.iter().map(|model| &model.name).collect();
    assert_eq!(names.len(), models.len(), "two models share a directory");
    for model in models {
        assert!(KINDS.contains(&model.kind.as_str()), "{}", model.name);
        assert!(!model.files.is_empty() && !model.paths.is_empty());
        // An archive in a format that is not extracted.
        for file in &model.files {
            let archive = [".tar.gz", ".tgz", ".xz", ".zip", ".tar"];
            assert!(!archive.iter().any(|end| file.name().ends_with(end)));
        }
        // `LocalModelConfig::directory` holds every file.
        let parts = model.paths.values().flat_map(|value| value.split(','));
        let parents: Vec<_> = parts.map(|part| Path::new(part).parent()).collect();
        assert!(
            parents.iter().all(|parent| *parent == parents[0]),
            "{}",
            model.name
        );
    }
}

#[test]
fn a_name_is_looked_for_among_the_models_of_its_kind() {
    assert_eq!(model("ten-vad").kind, "sherpa-onnx-vad");
    let error = find_local_model("ten-vad", Some("smart-turn")).unwrap_err();
    assert!(error.to_string().contains("known: smart-turn-v3.2-cpu"));
    assert!(find_local_model("ten", None).is_err());
    assert!(list_local_models(Some("vad")).is_err());
}

#[test]
fn a_file_is_pinned_over_https_under_a_plain_name() {
    let sha = "a".repeat(64);
    let file = ModelFile::new("https://host/a/model.onnx?download=1", &sha).unwrap();
    assert_eq!(file.name(), "model.onnx");
    for url in [
        "http://host/model.onnx",
        "https://host/",
        "https://host/..",
        "https://host/a\\b",
    ] {
        assert!(ModelFile::new(url, &sha).is_err(), "{url}");
    }
    for sha in ["", "A", &"A".repeat(64), &"g".repeat(64)] {
        assert!(ModelFile::new("https://host/model.onnx", sha).is_err());
    }
}

#[test]
fn the_models_directory_is_the_one_python_uses() {
    let home = || Some(PathBuf::from("/home/me"));
    let with = |set: &'static [(&str, &str)]| {
        models_dir_of(
            |name| {
                let found = set.iter().find(|(variable, _)| *variable == name);
                found.map(|(_, value)| PathBuf::from(value))
            },
            home(),
        )
        .unwrap()
    };
    assert_eq!(with(&[]), Path::new("/home/me/.cache/roomkit/models"));
    assert_eq!(
        with(&[("XDG_CACHE_HOME", "/cache")]),
        Path::new("/cache/roomkit/models")
    );
    assert_eq!(
        with(&[
            ("ROOMKIT_MODELS_DIR", "/models"),
            ("XDG_CACHE_HOME", "/cache")
        ]),
        Path::new("/models")
    );
    assert_eq!(
        with(&[("ROOMKIT_MODELS_DIR", ""), ("XDG_CACHE_HOME", "")]),
        Path::new("/home/me/.cache/roomkit/models")
    );
    assert!(matches!(
        models_dir_of(|_| None, None),
        Err(LocalModelError::NoModelsDir)
    ));
}

#[test]
fn a_downloaded_model_gives_its_files_and_settings() {
    let directory = tempfile::tempdir().unwrap();
    let root = Some(directory.path());
    let kroko = model("zipformer-fr-kroko-2025-08-06");
    let config = || local_model_config(&kroko.name, "sherpa-onnx-stt", root);
    let missing = config().unwrap_err().to_string();
    assert!(missing.contains("roomkit-local-models download zipformer-fr-kroko-2025-08-06"));

    let target = directory.path().join(&kroko.name);
    std::fs::create_dir(&target).unwrap();
    let marker = target.join(".roomkit-complete");
    std::fs::write(&marker, format!("{}\n", kroko.files[0].sha256())).unwrap();
    let found = config().unwrap();
    let files = target.join("sherpa-onnx-streaming-zipformer-fr-kroko-2025-08-06");
    assert_eq!(found.directory, files);
    assert_eq!(found.path("encoder").unwrap(), files.join("encoder.onnx"));
    assert!(found.path("voices").is_err());
    assert_eq!(found.settings["language"], "fr");

    // The files of another version are not this model.
    std::fs::write(&marker, "b".repeat(64)).unwrap();
    assert!(!is_downloaded(kroko, root).unwrap());
}
