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
        fs::File::open(dir.join(id))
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
