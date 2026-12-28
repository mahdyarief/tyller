use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
fn picture(width: u32) -> Vec<u8> {
    let mut bytes = vec![];
    png::Encoder::new(&mut bytes, width, 1)
        .write_header()
        .unwrap()
        .write_image_data(&vec![0; width as usize])
        .unwrap();
    bytes
}
fn context(f: &Fixture) -> Context {
    Context {
        workspace: f.workspace.clone(),
        space: f.key.space.clone(),
        activation: 1,
        caller: Caller::Desktop("main".into()),
    }
}
#[test]
fn limits_and_ownership() {
    let f = Fixture::new();
    let c = context(&f);
    let j = f.open();
    let png = picture(2048);
    for bad in [
        b"GIF89a".to_vec(),
        picture(2049),
        png[..png.len() - 1].to_vec(),
        vec![0; 2 * 1024 * 1024 + 1],
    ] {
        assert!(j.stage(&c, &STANDARD.encode(bad)).is_err());
    }
    let id = j.stage(&c, &STANDARD.encode(png)).unwrap();
    assert!(j.images("one", &[id]).is_err());
    assert!(j.images("one", &["../writer.lock".into()]).is_err());
    let quota = f.dir().join("media/quota");
    fs::File::create(&quota)
        .unwrap()
        .set_len(200 * 1024 * 1024)
        .unwrap();
    assert!(j
        .stage(&c, &STANDARD.encode(picture(1)))
        .unwrap_err()
        .contains("200 MiB"));
}
#[test]
fn committed_images_survive_replay_and_archive_only_once() {
    let f = Fixture::new();
    let mut j = f.open();
    let c = context(&f);
    let data = STANDARD.encode(picture(4));
    let ids = [j.stage(&c, &data).unwrap(), j.stage(&c, &data).unwrap()];
    let orphan = j.stage(&c, &data).unwrap();
    let submit = |j: &mut dyn Journal, c: &Context, images: &[String], text: &str| {
        j.submit(
            "req",
            Message {
                text,
                images,
                caller: Some(c),
            },
            &f.key,
            "desktop",
            ChatEngine::Codex,
            None,
        )
    };
    let mut other = context(&f);
    other.activation = 2;
    assert!(submit(&mut *j, &other, &ids, "").is_err());
    assert!(submit(&mut *j, &c, &[ids[0].clone(), ids[0].clone()], "").is_err());
    assert!(!submit(&mut *j, &c, &ids, "").unwrap().duplicate);
    drop(j);
    let dir = f.dir().join("media");
    for id in [&orphan, &ids[0]] {
        // Windows only changes the time through a writable handle.
        fs::OpenOptions::new()
            .write(true)
            .open(dir.join(id))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
    }
    let mut j = f.open();
    assert!(!dir.join(&orphan).exists());
    assert!(submit(&mut *j, &c, &ids, "").unwrap().duplicate);
    assert!(submit(&mut *j, &c, &[ids[1].clone(), ids[0].clone()], "").is_err());
    assert_eq!(j.images("one", &ids).unwrap()[0].data, data);
    assert!(j.images("two", &ids).is_err());
    let staged = j.stage(&c, &data).unwrap();
    let dest = archive(&f.workspace, &c.space, f._dir.path()).unwrap();
    assert!(dest.join("media").join(&ids[0]).exists());
    assert!(!dest.join("media").join(staged).exists());
    assert!(!fs::read_to_string(f.segment()).unwrap().contains(&data));
    fs::remove_file(dir.join(&ids[0])).unwrap();
    assert!(j.images("one", &ids).is_err());
    assert!(archive(&f.workspace, &c.space, f._dir.path()).is_err());
    drop(j);
    remove(&f.workspace, &f.key.space).unwrap();
    assert!(!dir.exists());
}
#[cfg(unix)]
#[test]
fn symlinked_media_directory_is_rejected() {
    let f = Fixture::new();
    let j = f.open();
    let c = context(&f);
    std::os::unix::fs::symlink(f._dir.path(), f.dir().join("media")).unwrap();
    assert!(j.stage(&c, &STANDARD.encode(picture(1))).is_err());
}

#[test]
fn first_utf8_chunk_owns_the_only_claim_and_handover_has_no_pixels() {
    let f = Fixture::new();
    let c = context(&f);
    let mut j = f.open();
    let data = STANDARD.encode(picture(2));
    let ids = [j.stage(&c, &data).unwrap()];
    let text = format!("{}𐍈", "\n".repeat(INPUT_BYTES - 4));
    let msg = || Message {
        text: &text,
        images: &ids,
        caller: Some(&c),
    };
    j.submit("split", msg(), &f.key, "desktop", ChatEngine::Codex, None)
        .unwrap();
    let key = TurnKey {
        turn: "second".into(),
        ..f.key.clone()
    };
    assert!(j
        .submit("again", msg(), &key, "desktop", ChatEngine::Codex, None)
        .is_err());
    drop(j);
    let j = f.open();
    let page = j.page(None).unwrap();
    assert!(matches!(&page.records[0].item,ChatItem::User{images,..} if images==&ids));
    assert!(
        matches!(&page.records[1].item,ChatItem::User{images,text,..} if images.is_empty() && text.ends_with('𐍈'))
    );
    let handover = |floor| {
        context::build(
            &Default::default(),
            "",
            "",
            &page,
            &Default::default(),
            floor,
            0,
        )
    };
    assert!(handover(0).contains("attached previously"));
    assert!(!handover(0).contains(&ids[0]));
    assert!(!handover(1).contains("attached previously"));
}

#[test]
fn jpeg_dimensions_animation_and_combined_limits() {
    let f = Fixture::new();
    let c = context(&f);
    let mut j = f.open();
    let mut png = picture(2);
    png.splice(33..33, [0, 0, 0, 0, b'a', b'c', b'T', b'L', 0, 0, 0, 0]);
    assert!(j.stage(&c, &STANDARD.encode(png)).is_err());
    let mut header = vec![
        255, 216, 255, 192, 0, 11, 8, 0, 1, 8, 1, 1, 1, 17, 0, 255, 218, 0, 8, 1, 1, 0, 0, 63, 0,
        1, 255, 217,
    ];
    assert!(j.stage(&c, &STANDARD.encode(&header)).is_err());
    header[10] = 0;
    header.truncate(header.len() - 2);
    header.resize(2 * 1024 * 1024 - 2, 1);
    header.extend([255, 217]);
    let data = STANDARD.encode(header);
    let ids: Vec<_> = (0..4).map(|_| j.stage(&c, &data).unwrap()).collect();
    let message = Message {
        text: "",
        images: &ids,
        caller: Some(&c),
    };
    assert_eq!(
        j.submit("many", message, &f.key, "desktop", ChatEngine::Codex, None)
            .err()
            .as_deref(),
        Some("image_message_too_large")
    );
    assert!(j.page(None).unwrap().records.is_empty());
}

#[test]
fn concurrent_claims_and_torn_queue_recover_atomically() {
    let f = Fixture::new();
    let c = context(&f);
    let j = f.open();
    let ids = [j.stage(&c, &STANDARD.encode(picture(2))).unwrap()];
    let claim = |name: &str| {
        let mut j = f.open();
        let key = TurnKey {
            turn: name.into(),
            ..f.key.clone()
        };
        j.submit(
            name,
            Message {
                text: "",
                images: &ids,
                caller: Some(&c),
            },
            &key,
            "desktop",
            ChatEngine::Codex,
            None,
        )
        .is_ok()
    };
    std::thread::scope(|scope| {
        let a = scope.spawn(|| claim("a"));
        let b = scope.spawn(|| claim("b"));
        assert_ne!(a.join().unwrap(), b.join().unwrap());
    });
    drop(j);
    let mut j = f.open();
    assert_eq!(j.recover().unwrap().queued.len(), 1);
    drop(j);
    let file = fs::OpenOptions::new()
        .write(true)
        .open(f.segment())
        .unwrap();
    file.set_len(file.metadata().unwrap().len() - 5).unwrap();
    drop(file);
    let mut j = f.open();
    assert!(j.recover().unwrap().queued.is_empty());
    assert!(j.page(None).unwrap().records.is_empty());
    assert!(claim("retry"));
}
