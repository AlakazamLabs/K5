//! What a virtual desktop shows behind its windows: one flat dark colour with
//! the brand's logo in the middle (the picture is encoded live on the CPU, so
//! it is still and plain).
//!
//! IceWM takes the background from its theme, and its `prefoverride` file
//! beats the theme (icewm-prefoverride(5)). Ours is written into a folder of
//! the desktop's own at every start and handed over in `ICEWM_PRIVCFG`. IceWM
//! then reads no other folder of the person's, so a person with an IceWM
//! folder of their own gets nothing from us: theirs stays in charge, whole.

use std::io;
use std::path::Path;

/// The folder IceWM reads a person's settings from.
pub const PRIVCFG: &str = "ICEWM_PRIVCFG";

/// The colour behind everything.
const COLOUR: [u8; 3] = [0x18, 0x13, 0x10];

/// `prefoverride`: the colour, and the picture centred at its own size.
fn prefoverride(picture: &str) -> String {
    let [r, g, b] = COLOUR;
    format!("DesktopBackgroundColor=\"rgb:{r:02x}/{g:02x}/{b:02x}\"\nDesktopBackgroundImage=\"{picture}\"\nDesktopBackgroundCenter=1\nDesktopBackgroundScaled=0\n")
}

/// `logo` (a PNG) blended onto the colour: IceWM draws a picture's
/// transparent parts as if they weren't. Without a logo that can be read, one
/// dot of the colour: an empty setting would leave the theme's picture.
fn picture(logo: &[u8]) -> io::Result<Vec<u8>> {
    let flat = match image::load_from_memory_with_format(logo, image::ImageFormat::Png) {
        Ok(i) => {
            let i = i.to_rgba8();
            image::RgbImage::from_fn(i.width(), i.height(), |x, y| {
                let [r, g, b, a] = i.get_pixel(x, y).0;
                let on = |c: u8, under: u8| ((u32::from(c) * u32::from(a) + u32::from(under) * (255 - u32::from(a)) + 127) / 255) as u8;
                image::Rgb([on(r, COLOUR[0]), on(g, COLOUR[1]), on(b, COLOUR[2])])
            })
        }
        Err(_) => image::RgbImage::from_pixel(1, 1, image::Rgb(COLOUR)),
    };
    let mut png = io::Cursor::new(Vec::new());
    flat.write_to(&mut png, image::ImageFormat::Png).map_err(io::Error::other)?;
    Ok(png.into_inner())
}

/// A path IceWM takes as it is: it splits this setting at commas and expands
/// `~`, `$` and wildcards in it.
fn plain(p: &Path) -> Option<&str> {
    p.to_str().filter(|s| s.starts_with('/') && s.chars().all(|c| c.is_alphanumeric() || "/._-+@ ".contains(c)))
}

/// Write the look into `dir` and return `dir`'s variable for the session's
/// environment; `None` when the person has settings of their own in `home`,
/// or IceWM couldn't take the path. `logo` is the brand's PNG, empty when it
/// has none.
pub fn prepare(home: &Path, dir: &Path, logo: &[u8]) -> io::Result<Option<(String, String)>> {
    if [".icewm", ".config/icewm"].iter().any(|d| std::fs::symlink_metadata(home.join(d)).is_ok()) {
        return Ok(None);
    }
    let file = dir.join("logo.png");
    let Some(path) = plain(&file) else { return Ok(None) };
    super::virtual_desktop::make_private_dir(dir)?;
    super::virtual_desktop::write_private(&file, &picture(logo)?)?;
    super::virtual_desktop::write_private(&dir.join("prefoverride"), prefoverride(path).as_bytes())?;
    Ok(Some((PRIVCFG.to_string(), dir.display().to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("k2-look-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).expect("a scratch folder");
        d
    }

    fn written(dir: &Path) -> image::RgbaImage {
        image::load_from_memory(&std::fs::read(dir.join("logo.png")).expect("the picture")).expect("a PNG").to_rgba8()
    }

    #[test]
    fn the_logo_is_centred_at_its_own_size_on_the_colour() {
        let home = scratch();
        let dir = home.join("d/icewm");
        // Red, half red, and nothing with white hidden in it.
        let logo = image::RgbaImage::from_fn(3, 2, |x, _| image::Rgba([[255, 0, 0, 255], [255, 0, 0, 128], [255, 255, 255, 0]][x as usize]));
        let mut png = io::Cursor::new(Vec::new());
        logo.write_to(&mut png, image::ImageFormat::Png).expect("a PNG");
        let var = prepare(&home, &dir, png.get_ref()).expect("written").expect("ours");
        assert_eq!(var, (PRIVCFG.to_string(), dir.display().to_string()));
        let i = written(&dir);
        assert_eq!(i.dimensions(), (3, 2));
        assert_eq!([0, 1, 2].map(|x| i.get_pixel(x, 0).0), [[255, 0, 0, 255], [140, 9, 8, 255], [0x18, 0x13, 0x10, 255]]);
        assert_eq!(
            std::fs::read_to_string(dir.join("prefoverride")).expect("the settings"),
            format!(
                "DesktopBackgroundColor=\"rgb:18/13/10\"\nDesktopBackgroundImage=\"{}/logo.png\"\nDesktopBackgroundCenter=1\nDesktopBackgroundScaled=0\n",
                dir.display()
            )
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// This build's own logo can be read, when it has one.
    #[test]
    fn the_brands_logo_can_be_read() {
        let logo = k2_brand::desktop_logo::PNG;
        assert!(logo.is_empty() || image::load_from_memory_with_format(logo, image::ImageFormat::Png).is_ok());
    }

    /// No logo, or bytes that are none: one dot of the colour, never an empty
    /// setting (the theme's own picture would come back).
    #[test]
    fn without_a_logo_there_is_only_the_colour() {
        let home = scratch();
        for (n, logo) in [("none", &b""[..]), ("broken", &b"\x89PNG\r\n\x1a\nno more"[..])] {
            let dir = home.join(n);
            prepare(&home, &dir, logo).expect("written").expect("ours");
            let i = written(&dir);
            assert_eq!((i.dimensions(), i.get_pixel(0, 0).0), ((1, 1), [0x18, 0x13, 0x10, 255]), "{n}");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_path_icewm_would_read_as_something_else_is_left_alone() {
        let home = scratch();
        for name in ["a,b", "$x", "x*", "a\"b"] {
            assert_eq!(prepare(&home, &home.join(name), b"").expect("fine"), None, "{name}");
            assert!(!home.join(name).exists(), "{name}");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_persons_own_settings_win_whole() {
        for own in [".icewm", ".config/icewm"] {
            let home = scratch();
            std::fs::create_dir_all(home.join(own)).expect("their folder");
            assert_eq!(prepare(&home, &home.join("d"), b"").expect("fine"), None, "{own}");
            assert!(!home.join("d").exists(), "{own}: nothing of ours is written");
            let _ = std::fs::remove_dir_all(&home);
        }
    }
}
