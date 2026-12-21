//! The CAD core's hooks (`.dxf`, 0.47.2): K2's adapter over K2 Cores'
//! std-only functions, `k2_mpc_dxf::hooks::{empty_doc, render_within}`. The
//! picture is drawn in the worker program ([`super::draw`]), which calls the
//! pack's `render_within`; here is only what the caller gets.
//!
//! - `doc new plan.dxf [--opt units=mm] [--opt layers=WALLS:1,DOORS]`: the
//!   pack's template (DXF 2018, the units, layer `0` and the starting
//!   layers; deterministic). Its options are `units` and `layers`; any other
//!   is its `unknown_option` (400).
//! - `doc view plan.dxf --out view.svg|view.png [--region box:…] [--layers …]`:
//!   the pack's picture of model space, SVG (`draw::view_svg`) or PNG (its
//!   own rasterizer, stroke font and encoder; deterministic; text is
//!   printable ASCII, other characters draw as a box). The picture is capped
//!   at K2's [`MAX_RENDER_BYTES`]; past it the pack
//!   answers `too_large`, a 400 that says to ask for a `--region`, fewer
//!   `--layers` or a smaller `--max-px` (a 4096 px drawing is about 400 KB).
//!   Those make a smaller picture, not a smaller read: the whole drawing is
//!   read whatever is asked for, so the memory and time refusals don't name them.
//!
//! The pack's refusals map one to one: `Bad{code,message}` (400, exit 2:
//! `bad_region`, `bad_max_px`, `too_large`, ...), `Unreadable{message}`
//! (422 `unreadable`, exit 4); its `Unsupported{message}` is ours
//! `Unsupported` for a format it doesn't draw, else `UnsupportedFile` with
//! its message (a binary DXF: 422 `unsupported`, exit 4, since 0.47.6).
//!
//! With the `cad-hooks` feature (on by default since 0.47.6) this compiles
//! against the vendored pack and is listed in `BUILT_IN`, and the tests
//! below run against the pack itself. A test build without the feature
//! (`--no-default-features`) builds it against `pack`, a stand-in with the
//! pack's exact names and shapes.

use super::{draw, CoreHooks, EmptyDocOpts, HookError, Ready, RenderOpts, Rendered, MAX_RENDER_BYTES};

#[cfg(feature = "cad-hooks")]
use k2_mpc_dxf::hooks as pack;

/// A stand-in for `k2_mpc_dxf::hooks` with its names and signatures (the
/// pack's own tests pin its output; these pin the adapter around it).
#[cfg(not(feature = "cad-hooks"))]
pub mod pack {
    use std::collections::BTreeMap;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum HookError {
        Bad { code: String, message: String },
        Unreadable { message: String },
        Unsupported { message: String },
    }

    pub const EMPTY_DOC_OPTIONS: [&str; 2] = ["units", "layers"];

    pub fn empty_doc(ext: &str, name: &str, opts: &BTreeMap<String, String>) -> Result<Vec<u8>, HookError> {
        let _ = name;
        if !ext.eq_ignore_ascii_case("dxf") {
            return Err(HookError::Unsupported { message: format!("the CAD pack makes .dxf files, not .{ext}") });
        }
        if let Some(k) = opts.keys().find(|k| !EMPTY_DOC_OPTIONS.contains(&k.as_str())) {
            return Err(HookError::Bad { code: "unknown_option".into(), message: format!("no option {k:?}") });
        }
        let units = opts.get("units").map_or("mm", String::as_str);
        Ok(format!("0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n{units}\n0\nENDSEC\n0\nEOF\n").into_bytes())
    }
}

/// The CAD core's hooks.
pub struct Cad;

/// The one instance `BUILT_IN` lists.
pub static CAD: Cad = Cad;

/// The pack's refusal of a new drawing as ours.
fn error_of(e: pack::HookError) -> HookError {
    match e {
        pack::HookError::Bad { code, message } => HookError::Bad { code, message },
        pack::HookError::Unreadable { message } => HookError::Unreadable { message },
        pack::HookError::Unsupported { message } => HookError::UnsupportedFile { message },
    }
}

/// [`CoreHooks::render`] in the turn `ready` holds, under a byte cap
/// (`MAX_RENDER_BYTES` in use).
fn render_capped(ready: &draw::Ready, doc: &[u8], opts: &RenderOpts, max_bytes: usize) -> Result<Rendered, HookError> {
    draw::draw(ready, "dxf", doc, opts, max_bytes).map_err(|e| match e {
        HookError::Bad { code, message } if code == "too_large" => HookError::Bad {
            code,
            message: format!("{message} (a --region, fewer --layers or a smaller --max-px draws less)"),
        },
        e => e,
    })
}

impl CoreHooks for Cad {
    fn core(&self) -> &'static str {
        k2_core::docs_cores::CAD
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["dxf"]
    }

    fn empty_doc(&self, opts: &EmptyDocOpts) -> Result<Vec<u8>, HookError> {
        pack::empty_doc(&opts.ext, &opts.name, &opts.options).map_err(error_of)
    }

    fn render(&self, doc: &[u8], opts: &RenderOpts) -> Result<Rendered, HookError> {
        render_capped(&draw::ready()?, doc, opts, MAX_RENDER_BYTES)
    }

    fn ready(&self) -> Result<Ready, HookError> {
        draw::ready().map(Ready::Draw)
    }

    fn render_ready(&self, ready: &Ready, doc: &[u8], opts: &RenderOpts) -> Result<Rendered, HookError> {
        match ready {
            Ready::Draw(r) => render_capped(r, doc, opts, MAX_RENDER_BYTES),
            Ready::Nothing => self.render(doc, opts),
        }
    }

    fn renders(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::RenderFormat;
    use super::*;
    use std::collections::BTreeMap;

    fn new_opts(options: &[(&str, &str)]) -> EmptyDocOpts {
        EmptyDocOpts {
            ext: "dxf".into(),
            name: "plan.dxf".into(),
            options: options.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>(),
        }
    }

    fn view(format: RenderFormat, region: Option<&str>) -> RenderOpts {
        RenderOpts { format, region: region.map(str::to_string), layers: vec!["WALLS".into()], max_px: 800, version: 7 }
    }

    #[test]
    fn it_serves_dxf_for_the_cad_core_and_draws_png_and_svg() {
        assert_eq!((CAD.core(), CAD.extensions()), (k2_core::docs_cores::CAD, &["dxf"][..]));
        assert!(CAD.renders());
        assert_eq!(CAD.render_formats(), &[RenderFormat::Png, RenderFormat::Svg], "the pack rasterizes since 3ee27ed");
    }

    #[test]
    fn a_new_drawing_is_the_packs_and_deterministic() {
        let a = CAD.empty_doc(&new_opts(&[("units", "m")])).expect("an empty drawing");
        assert_eq!(a, CAD.empty_doc(&new_opts(&[("units", "m")])).expect("again"), "deterministic");
        let text = String::from_utf8(a).expect("a DXF is text");
        assert!(text.contains("SECTION") && text.trim_end().ends_with("EOF"), "a DXF: {text}");
        match CAD.empty_doc(&new_opts(&[("colour", "red")])) {
            Err(HookError::Bad { code, .. }) => assert_eq!(code, "unknown_option"),
            other => panic!("an option the pack doesn't take: {other:?}"),
        }
    }

    #[test]
    fn a_render_is_the_packs_svg_or_png() {
        let doc = CAD.empty_doc(&new_opts(&[])).expect("an empty drawing");
        let svg = CAD.render(&doc, &view(RenderFormat::Svg, Some("box:0,0,10,5"))).expect("an SVG");
        assert!(super::super::check_rendered(&svg).is_ok(), "{svg:?}");
        assert!(matches!(&svg, Rendered::Svg(s) if s.starts_with("<svg")), "{svg:?}");
        let png = CAD.render(&doc, &view(RenderFormat::Png, None)).expect("a PNG");
        assert!(matches!(&png, Rendered::Png(_)) && super::super::check_rendered(&png).is_ok(), "a real PNG: {png:?}");
        assert_eq!(png, CAD.render(&doc, &view(RenderFormat::Png, None)).expect("again"), "deterministic");
        match CAD.render(&doc, &view(RenderFormat::Svg, Some("page 3"))) {
            Err(HookError::Bad { code, .. }) => assert_eq!(code, "bad_region"),
            other => panic!("a region the pack doesn't take: {other:?}"),
        }
        match CAD.render(b"not a drawing", &view(RenderFormat::Svg, None)) {
            Err(HookError::Unreadable { .. }) => {}
            other => panic!("bytes that don't read: {other:?}"),
        }
    }

    /// K2's cap goes to the pack (`render_within`); past it, a clear 400.
    #[test]
    fn past_the_cap_is_a_clear_too_large() {
        let doc = CAD.empty_doc(&new_opts(&[])).expect("an empty drawing");
        let ready = draw::ready().expect("a turn");
        match render_capped(&ready, &doc, &view(RenderFormat::Png, None), 16) {
            Err(HookError::Bad { code, message }) => {
                assert_eq!(code, "too_large");
                assert!(message.contains("--region") && message.contains("--max-px"), "what to do: {message}");
            }
            other => panic!("over the cap: {other:?}"),
        }
        assert!(render_capped(&ready, &doc, &view(RenderFormat::Png, None), MAX_RENDER_BYTES).is_ok());
    }

    #[test]
    fn the_packs_refusals_map_one_to_one() {
        let bad = pack::HookError::Bad { code: "name_taken".into(), message: "m".into() };
        assert_eq!(error_of(bad), HookError::Bad { code: "name_taken".into(), message: "m".into() });
        assert_eq!(error_of(pack::HookError::Unreadable { message: "m".into() }), HookError::Unreadable { message: "m".into() });
        assert_eq!(error_of(pack::HookError::Unsupported { message: "m".into() }), HookError::UnsupportedFile { message: "m".into() });
        let binary = b"AutoCAD Binary DXF\r\n\x1a\x00\x00\x00\x00\x00";
        for f in [RenderFormat::Png, RenderFormat::Svg] {
            assert!(matches!(CAD.render(binary, &view(f, None)), Err(HookError::UnsupportedFile { .. })), "a file it can't draw, {f:?}");
        }
    }
}
