//! The only CesiumJS 1.146.0 runtime files allowed in the embedded viewer.
//! Original digests, before applying the local CSP compatibility change.
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path};
pub const FILES: [(&str, &str); 10] = [
    (
        "Assets/Images/ion-credit.png",
        "721870C1417E20D25E2D1B834E80C66908418E459DCF76C95BF2997DC0733289",
    ),
    (
        "Assets/Textures/NaturalEarthII/1/0/0.jpg",
        "3F40B94A0ADB4EFE212899374D3DD2BC7ABE0491CE3A30D89F4392F498A328CF",
    ),
    (
        "Assets/Textures/NaturalEarthII/1/0/1.jpg",
        "76393F9322C791564A9DC9529822637FDCC8B63418BE502F4EF0AB9CA2708664",
    ),
    (
        "Assets/Textures/NaturalEarthII/1/1/0.jpg",
        "CEC03089C65AC612EF0655739FD1C66E068A98739AEC325BA8743ACA7338E6F1",
    ),
    (
        "Assets/Textures/NaturalEarthII/1/1/1.jpg",
        "B1B860B99FD3FDC1A91EB09576563EFD5CC91D95F4E869FB436A35C4FF8994C6",
    ),
    (
        "Assets/Textures/NaturalEarthII/1/2/0.jpg",
        "7C59FF20319379AFEA17D029FCA11EA497FD16A4F9DA574137948B0631C71C63",
    ),
    (
        "Assets/Textures/NaturalEarthII/1/2/1.jpg",
        "ED0209EF589D9CC34A26663F8C9ECDD63DE705482692290328CFD2FFF984451D",
    ),
    (
        "Assets/Textures/NaturalEarthII/1/3/0.jpg",
        "D7FA5CD581A7B1D004D6DFCF329A09CD51859DD503F864A85756A35A456A0030",
    ),
    (
        "Assets/Textures/NaturalEarthII/1/3/1.jpg",
        "8637ACF2981F7209EC449A5812C855650A7EEECA5BD8A9D328310BB2A5295B39",
    ),
    (
        "Cesium.js",
        "A5AB7E638F51D3BC5A6C710A79C9AECEA42D9252B5CD2DAD34980EA771C2C9AF",
    ),
];

pub fn read(base: &Path, rel: &str, expected: &str) -> io::Result<Vec<u8>> {
    let file = base.join(rel);
    let meta = file.symlink_metadata()?;
    if !meta.is_file()
        || meta.len() > 8 * 1024 * 1024
        || !file.canonicalize()?.starts_with(base.canonicalize()?)
    {
        return Err(io::Error::other(format!("invalid viewer asset: {rel}")));
    }
    let bytes = fs::read(file)?;
    if format!("{:X}", Sha256::digest(&bytes)) != expected {
        return Err(io::Error::other(format!(
            "wrong CesiumJS 1.146.0 digest: {rel}"
        )));
    }
    Ok(bytes)
}
