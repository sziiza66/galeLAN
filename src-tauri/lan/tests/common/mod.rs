use std::{fs::File, io::Write, path::Path};

use gale_lan::{Draft, Package, PublicMod, Repository, Selection};
use uuid::Uuid;
use zip::{ZipWriter, write::SimpleFileOptions};

pub const GAME: &str = "lethal-company";

pub fn make_zip(path: &Path, name: &str, version: &str, content: &[u8], entry: &str) {
    let mut z = ZipWriter::new(File::create(path).unwrap());
    let opts = SimpleFileOptions::default();
    z.start_file("manifest.json", opts).unwrap();
    let meta = serde_json::json!({"name":name,"version_number":version,"description":"demo","website_url":"","dependencies":[]});
    z.write_all(meta.to_string().as_bytes()).unwrap();
    z.start_file(entry, opts).unwrap();
    z.write_all(content).unwrap();
    z.finish().unwrap();
}

pub fn publish(repo: &Repository, dir: &Path, name: &str, content: &[u8]) -> Package {
    let path = dir.join(format!("{name}.zip"));
    make_zip(&path, name, "1.0.0", content, "BepInEx/plugins/demo.txt");
    repo.publish_zip(GAME, path).unwrap()
}

pub fn draft(p: &Package) -> Draft {
    Draft {
        game: GAME.to_owned(),
        name: "Friends".into(),
        mods: vec![
            Selection::Thunderstore(PublicMod {
                package_uuid: Uuid::from_u128(101),
                version_uuid: Uuid::from_u128(102),
                full_name: "BepInEx-BepInExPack-5.4.2305".into(),
                enabled: true,
            }),
            Selection::Lan {
                version_uuid: p.version_uuid,
                enabled: false,
            },
        ],
    }
}
