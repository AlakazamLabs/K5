//! `look.mark` and `look.favicons`: the web renderer's logo (the top-left
//! menu button) and its folder of browser-tab icons. scripts/brand-values.mjs
//! reads them and checks the files themselves (their kind, size and
//! contents, as scripts/brand/lint.py does); this reader checks their
//! paths' shape and keeps neither. Both are optional and never inherited.

use super::*;

/// The two fields' shapes, when the file sets them.
pub(super) fn check_web_look(doc: &toml::Table) -> Result<(), String> {
    get_str(doc, "look", "mark", check_mark_path)?;
    get_str(doc, "look", "favicons", check_inside_path)?;
    Ok(())
}

/// A path inside the brand folder: relative, parts split by `/`, no `.`
/// or `..` part.
fn check_inside_path(v: &str, field: &str) -> Result<(), String> {
    check_rel_path(v, field)?;
    if v.split('/').any(|p| p == "." || p == "..") {
        return Err(format!("{field} {v:?} must be inside the brand folder (no . or .. part)"));
    }
    Ok(())
}

/// `look.mark`: an `.svg` or `.png` file inside the brand folder.
fn check_mark_path(v: &str, field: &str) -> Result<(), String> {
    check_inside_path(v, field)?;
    if !(v.ends_with(".svg") || v.ends_with(".png")) {
        return Err(format!("{field} {v:?} must be an .svg or a .png file"));
    }
    Ok(())
}

/// The logo a virtual desktop shows behind its windows, read from
/// `brand_dir`: the brand's own `<look.icons>/128x128.png`. None without the
/// field or the file, or when it isn't a PNG: never another brand's.
pub fn desktop_logo_file(brand: &Brand, brand_dir: &Path) -> Option<std::path::PathBuf> {
    let icons = brand.fields.icons.as_ref()?;
    let f = icons.split(['/', '\\']).filter(|s| !s.is_empty()).fold(brand_dir.to_path_buf(), |p, seg| p.join(seg)).join("128x128.png");
    std::fs::read(&f).is_ok_and(|d| d.starts_with(b"\x89PNG\r\n\x1a\n")).then_some(f)
}

/// The `desktop_logo` module the build script appends to `$OUT_DIR/brand.rs`.
pub fn render_desktop_logo(file: Option<&Path>) -> Result<String, String> {
    let bytes = match file {
        Some(f) => format!("include_bytes!({:?})", f.to_str().ok_or_else(|| format!("the logo's path {} is not UTF-8", f.display()))?),
        None => "&[]".to_string(),
    };
    Ok(format!(
        "/// The logo behind a virtual desktop's windows (brand_file_look.rs).\npub mod desktop_logo {{\n    /// A PNG; empty when the brand has none.\n    pub const PNG: &[u8] = {bytes};\n}}\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{default_file, refused, repo, TempBrand};
    use super::*;

    /// brand/xy's own file with `extra` after its accent line.
    fn xy_look(extra: &str) -> String {
        let xy = std::fs::read_to_string(repo("brand/xy/brand.toml")).expect("read brand/xy");
        let accent = "accent = \"#3A6FF7\"\n";
        assert_eq!(xy.matches(accent).count(), 1, "brand/xy holds its accent once");
        xy.replacen(accent, &format!("{accent}{extra}"), 1)
    }

    /// A mark and a favicons folder load; the reader keeps neither, so the
    /// fields are brand/xy's own.
    #[test]
    fn a_mark_and_favicons_load() {
        let plain = TempBrand::new("look-plain", Some(&xy_look("")));
        let with = TempBrand::new("look-mark", Some(&xy_look("mark = \"icons/mark.svg\"\nfavicons = \"icons/favicons\"\n")));
        let a = load(&plain.file(), &default_file()).expect("brand/xy loads");
        let b = load(&with.file(), &default_file()).expect("a mark and favicons load");
        assert_eq!(a.fields, b.fields);
    }

    /// A path out of the brand folder, an absolute one, or a mark that is
    /// not an .svg or a .png is refused, naming the field.
    #[test]
    fn a_mark_or_favicons_of_the_wrong_shape_is_refused() {
        for (i, (extra, want)) in [
            ("mark = \"../mark.svg\"", "look.mark \"../mark.svg\" must be inside the brand folder"),
            ("mark = \"/mark.svg\"", "look.mark \"/mark.svg\" must be a folder from the brand folder"),
            ("mark = \"icons/mark.jpg\"", "look.mark \"icons/mark.jpg\" must be an .svg or a .png file"),
            ("favicons = \"icons/../..\"", "look.favicons \"icons/../..\" must be inside the brand folder"),
        ]
        .iter()
        .enumerate()
        {
            refused(&format!("look-shape-{i}"), &xy_look(&format!("{extra}\n")), want);
        }
    }

    /// Each brand's own logo, and none rather than another brand's.
    #[test]
    fn the_desktop_logo_is_the_brands_own_or_none() {
        let k5 = load(&repo("brand/k5/brand.toml"), &default_file()).expect("brand/k5 loads");
        let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads");
        let k2 = load(&default_file(), &default_file()).expect("brand/k2 loads");
        let own = desktop_logo_file(&k5, &repo("brand/k5")).expect("K5's logo");
        assert_eq!(own, repo("brand/k5/icons/128x128.png"));
        let partner = desktop_logo_file(&xy, &repo("brand/xy")).expect("a partner's logo");
        assert_eq!(partner, repo("brand/xy/assets/icons/128x128.png"));
        assert_ne!(std::fs::read(&own).expect("read"), std::fs::read(&partner).expect("read"));
        assert_eq!(desktop_logo_file(&k2, &repo("brand/k2")), None, "no icon folder in the pack");
        let bare = TempBrand::new("desktop-logo", None);
        assert_eq!(desktop_logo_file(&k5, bare.file().parent().expect("its folder")), None, "a pack without the file");
        assert!(render_desktop_logo(None).expect("renders").contains("PNG: &[u8] = &[];"));
        assert!(render_desktop_logo(Some(&own)).expect("renders").contains("include_bytes!("));
    }
}
