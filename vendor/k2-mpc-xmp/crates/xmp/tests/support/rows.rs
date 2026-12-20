//! The writer's rows, run by `tests/patch.rs` and, under the planted bugs, by
//! `tests/mutants.rs`. A row returns `Err` naming what it found.

use k2_mpc_xmp::xmp::{Change, Limits, NewValue, Packet, NS_CRS, NS_XMP};

use super::{plain, rich, sidecar, Opts, P};

fn read(b: &[u8], what: &str) -> Result<Packet, String> {
    Packet::parse(b, &Limits::default()).map_err(|e| format!("{what} doesn't read: {e}"))
}

/// `b` with `ns`'s `name` set to `v`.
fn set(b: &[u8], ns: &str, name: &str, v: &str) -> Result<Vec<u8>, String> {
    let c = Change::Set {
        ns: ns.into(),
        name: name.into(),
        value: NewValue::Text(v.into()),
    };
    read(b, "the file")?
        .patch(&[c], &Limits::default())
        .map_err(|e| format!("the writer refused its own output: {e}"))
}

/// One property set, in every form a sidecar is spelled: every other one is still there, its
/// text as it was, and there is no new one.
pub fn row_a_write_keeps_every_other_property() -> Result<(), String> {
    for o in Opts::all() {
        let b = sidecar(&o, &rich());
        let before = read(&b, "the file")?;
        let after = read(&set(&b, NS_XMP, "Rating", "5")?, "the written file")?;
        for p in before.props.iter().filter(|p| p.name != "Rating") {
            match after.get(&p.ns, &p.name) {
                None => return Err(format!("{} isn't in the written file: {o:?}", p.qname)),
                Some(q) if after.source(q) != before.source(p) => {
                    return Err(format!("{} changed: {o:?}", p.qname))
                }
                Some(_) => {}
            }
        }
        if after.props.len() != before.props.len() {
            return Err(format!(
                "{} properties, {} before: {o:?}",
                after.props.len(),
                before.props.len()
            ));
        }
    }
    Ok(())
}

/// A property of a namespace the file doesn't bind, where the file binds that namespace's usual
/// prefix to another one: it reads back in its own namespace, and the other has nothing new.
pub fn row_a_new_property_is_in_its_own_namespace() -> Result<(), String> {
    const OTHER: &str = "urn:another-namespace";
    let b = String::from_utf8(plain(&[P::S("xmp", "Rating", "1".into())]))
        .map_err(|e| e.to_string())?
        .replace(
            &format!("xmlns:crs=\"{NS_CRS}\""),
            &format!("xmlns:crs=\"{OTHER}\""),
        );
    if !b.contains(OTHER) {
        return Err("setup: the prefix isn't bound to another namespace".into());
    }
    let out = set(b.as_bytes(), NS_CRS, "Exposure2012", "+1.00")?;
    let after = read(&out, "the written file")?;
    if after.get(OTHER, "Exposure2012").is_some() {
        return Err("the new property is in the namespace its usual prefix names here".into());
    }
    match after.get(NS_CRS, "Exposure2012") {
        Some(_) => Ok(()),
        None => Err("the new property isn't in its namespace".into()),
    }
}

/// A value made longer, then shorter, in every wrapped form: the padding takes the difference,
/// so the file keeps its length, and all that differs is the value and the padding.
pub fn row_the_padding_takes_a_change_in_length() -> Result<(), String> {
    let mut wrapped = 0;
    for o in Opts::all().into_iter().filter(|o| o.xpacket) {
        let b = sidecar(&o, &rich());
        let before = read(&b, "the file")?;
        let off = if o.bom { 3 } else { 0 };
        let pad = before
            .wrapper
            .padding
            .clone()
            .ok_or("setup: a wrapped file has no padding")?;
        let label = before
            .get(NS_XMP, "Label")
            .ok_or("setup: no label")?
            .at
            .range();
        for v in ["A much longer label than it had", "R"] {
            let out = set(&b, NS_XMP, "Label", v)?;
            if out.len() != b.len() {
                return Err(format!(
                    "the file is {} bytes, {} before, with the label {v:?}: {o:?}",
                    out.len(),
                    b.len()
                ));
            }
            let after = read(&out, "the written file")?;
            let Some(now) = &after.wrapper.padding else {
                return Err(format!("the written file has no padding, at {v:?}: {o:?}"));
            };
            let (had, has) = (pad.start, now.start);
            // up to the label, from its end to the padding, and after the padding
            let same = b[..off + label.start] == out[..off + label.start]
                && b[off + label.end..off + had] == out[off + has - (had - label.end)..off + has]
                && b[off + pad.end..] == out[off + pad.end..];
            if !same {
                return Err(format!("bytes beside the label changed, at {v:?}: {o:?}"));
            }
            wrapped += 1;
        }
    }
    if wrapped == 0 {
        return Err("setup: no wrapped form was tried".into());
    }
    Ok(())
}
