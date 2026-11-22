//! Loop unrolling for the spatial stage's shaders (#152).
//!
//! The spatial passes sum up to 25 taps per pixel in loops whose bounds
//! are uniforms. Compiled as loops, every tap paid for the loop's
//! bookkeeping (naga's forced loop bound included) and for looking up its
//! weight by a dynamic index into the uniform; on Apple GPUs that was most
//! of the stage's time. Each such loop in the WGSL source names the
//! kernel radius that bounds it and skips, by a test inside its body,
//! every tap beyond its kernel's radius:
//!
//! ```text
//! for (var t = -reach; t <= reach; t++) { // unrolled over REACH
//!     let q = p.x + t;
//!     if abs(t) <= reach && q >= 0 && q < size.x {
//!         ...
//!     }
//! }
//! ```
//!
//! [`unrolled`] writes such a loop out once per counter value from
//! `-REACH` to `REACH`, each copy a block that declares the counter as a
//! `const`, so every index the counter feeds is a constant the shader
//! compiler resolves. The copies run in the loop's order and each skips
//! exactly what the loop's iteration skipped, so the sums are the same
//! operations in the same order: for a kernel whose radius is at most the
//! bound, the unrolled shader computes the same bits as the loop. A marked
//! body must not `continue` or `break`, which a block cannot.
//!
//! The bounds are each kernel's own radii rather than the widest, so the
//! compositor compiles a kernel's passes for it: copies a kernel never
//! runs still cost (unrolled to the widest reach, a masked kernel ran half
//! as fast again).

/// `source` with each loop marked `// unrolled over NAME` written out over
/// `-NAME..=NAME`, `NAME`'s value from `bounds`.
///
/// # Panics
///
/// On a marked loop that is not `for (var NAME = -BOUND; NAME <= BOUND;
/// NAME++) {`, whose bound `bounds` does not name, whose closing brace is
/// not at its indentation, or whose body holds `continue`, `break` or
/// another marked loop: the sources are this crate's own, and a test
/// unrolls them all.
pub(crate) fn unrolled(source: &str, bounds: &[(&str, u32)]) -> String {
    let mut output = String::with_capacity(source.len() * 8);
    let mut lines = source.lines();
    while let Some(line) = lines.next() {
        let Some((header, bound)) = line.split_once(" { // unrolled over ") else {
            output.push_str(line);
            output.push('\n');
            continue;
        };
        let indent = &line[..line.len() - line.trim_start().len()];
        let name = counter(header.trim_start()).unwrap_or_else(|| panic!("unrolled loop: {line}"));
        let reach = bounds
            .iter()
            .find_map(|(bound_name, value)| (*bound_name == bound).then_some(i64::from(*value)))
            .unwrap_or_else(|| panic!("unrolled loop over unknown {bound}: {line}"));
        let close = format!("{indent}}}");
        let body: Vec<&str> = lines
            .by_ref()
            .take_while(|body_line| *body_line != close)
            .collect();
        for body_line in &body {
            let code = body_line.trim_start();
            assert!(
                !code.starts_with("continue")
                    && !code.starts_with("break")
                    && !code.contains(" { // unrolled"),
                "unrolled loop over {name}: {code}",
            );
        }
        for value in -reach..=reach {
            output.push_str(&format!(
                "{indent}{{\n{indent}    const {name} = {value};\n"
            ));
            for body_line in &body {
                output.push_str(body_line);
                output.push('\n');
            }
            output.push_str(&close);
            output.push('\n');
        }
    }
    output
}

/// The counter `NAME` of `for (var NAME = -BOUND; NAME <= BOUND; NAME++)`.
fn counter(header: &str) -> Option<&str> {
    let inner = header.strip_prefix("for (var ")?.strip_suffix(')')?;
    let mut clauses = inner.split(';').map(str::trim);
    let (name, first) = clauses.next()?.split_once(" = ")?;
    let (test_name, last) = clauses.next()?.split_once(" <= ")?;
    let step = clauses.next()?;
    (clauses.next().is_none()
        && test_name == name
        && first.strip_prefix('-') == Some(last)
        && step == format!("{name}++"))
    .then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOP: &str = "    for (var t = -r; t <= r; t++) { // unrolled over R\n        if abs(t) <= r {\n            s += t * 2;\n        }\n    }\n";

    #[test]
    fn writes_each_marked_loop_out_in_order() {
        let source = format!("fn f(r: i32) -> i32 {{\n    var s = 0;\n{LOOP}    return s;\n}}\n");
        assert_eq!(
            unrolled(&source, &[("R", 1)]),
            "fn f(r: i32) -> i32 {\n    var s = 0;\n    {\n        const t = -1;\n        if abs(t) <= r {\n            s += t * 2;\n        }\n    }\n    {\n        const t = 0;\n        if abs(t) <= r {\n            s += t * 2;\n        }\n    }\n    {\n        const t = 1;\n        if abs(t) <= r {\n            s += t * 2;\n        }\n    }\n    return s;\n}\n",
        );
        assert_eq!(
            unrolled(LOOP, &[("R", 0)]),
            "    {\n        const t = 0;\n        if abs(t) <= r {\n            s += t * 2;\n        }\n    }\n",
        );
    }

    #[test]
    fn leaves_other_loops_alone() {
        let source = "    for (var t = 0; t < 4; t++) {\n        s += t;\n    }\n";
        assert_eq!(unrolled(source, &[]), source);
    }

    #[test]
    #[should_panic(expected = "unrolled loop over t: continue;")]
    fn refuses_a_body_that_continues() {
        unrolled(
            "    for (var t = -r; t <= r; t++) { // unrolled over R\n        continue;\n    }\n",
            &[("R", 1)],
        );
    }

    #[test]
    #[should_panic(expected = "unrolled loop:")]
    fn refuses_a_loop_it_cannot_count() {
        unrolled(
            "    for (var t = 0; t < r; t++) { // unrolled over R\n    }\n",
            &[("R", 1)],
        );
    }

    #[test]
    #[should_panic(expected = "unrolled loop over unknown R:")]
    fn refuses_an_unknown_bound() {
        unrolled(LOOP, &[]);
    }

    /// The shipped spatial sources unroll into valid WGSL at every bound.
    #[test]
    fn unrolls_the_spatial_shaders() {
        let plain = include_str!("spatial.wgsl");
        let rich = [plain, include_str!("spatial_rich.wgsl")].concat();
        let mask = include_str!("mask.wgsl");
        let local = include_str!("spatial_local.wgsl");
        let rich_local = [&rich, mask, local].concat();
        let presence = include_str!("spatial_presence.wgsl");
        let presence_local = [
            &rich,
            presence,
            mask,
            local,
            include_str!("spatial_presence_local.wgsl"),
        ]
        .concat();
        let sources = [plain, &rich, &rich_local, &presence_local];
        for (source, loops) in sources.iter().zip([4, 7, 8, 13]) {
            assert_eq!(source.matches(" { // unrolled over ").count(), loops);
        }
        for reach in 0..=image_domain::MAX_KERNEL_RADIUS {
            for source in sources {
                let bounds = [
                    ("REACH", reach),
                    ("MASK_REACH", 12 - reach),
                    ("BAND_REACH", reach),
                    ("FINE_REACH", reach),
                    ("COARSE_REACH", 12 - reach),
                    ("PRESENCE_REACH", reach),
                ];
                let expanded = unrolled(source, &bounds);
                assert!(!expanded.contains(" { // unrolled"));
                let module = wgpu::naga::front::wgsl::parse_str(&expanded)
                    .unwrap_or_else(|error| panic!("{}", error.emit_to_string(&expanded)));
                wgpu::naga::valid::Validator::new(
                    wgpu::naga::valid::ValidationFlags::all(),
                    wgpu::naga::valid::Capabilities::empty(),
                )
                .validate(&module)
                .expect("valid unrolled WGSL");
            }
        }
    }

    /// The body of `entry` in `source`, from its `fn` line to its closing
    /// brace.
    fn entry<'source>(source: &'source str, entry: &str) -> &'source str {
        let start = source
            .find(&format!("fn {entry}("))
            .unwrap_or_else(|| panic!("no {entry}"));
        let end = start + source[start..].find("\n}\n").expect("closing brace") + 3;
        &source[start..end]
    }

    /// The local columns (#198) are the global ones with the amounts read
    /// per pixel, and nothing else.
    #[test]
    fn local_columns_mirror_the_global_ones() {
        for (global, global_entry, local, local_entry) in [
            (
                include_str!("spatial_rich.wgsl"),
                "columns_rich_main",
                include_str!("spatial_local.wgsl"),
                "columns_rich_local_main",
            ),
            (
                include_str!("spatial_presence.wgsl"),
                "columns_presence_main",
                include_str!("spatial_presence_local.wgsl"),
                "columns_presence_local_main",
            ),
        ] {
            let expected = entry(global, global_entry)
                .replace(global_entry, local_entry)
                .replace("rich.texture.z", "amounts.x")
                .replace("rich.clarity.x", "amounts.y");
            let amounts =
                "    let amounts = local_amounts(p, vec2<f32>(rich.texture.z, rich.clarity.x));\n";
            let local = entry(local, local_entry);
            assert_eq!(local.matches(amounts).count(), 1, "{local_entry}");
            assert_eq!(local.replacen(amounts, "", 1), expected, "{local_entry}");
        }
    }
}
