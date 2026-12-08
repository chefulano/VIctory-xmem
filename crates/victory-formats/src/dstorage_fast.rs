//! Opt-in DirectStorage fast decode + detile + OS-slab controls
//! (`VICTORY_DSTORAGE_FAST`, default OFF).
//!
//! `VICTORY_DSTORAGE_FAST` accepts:
//! - unset / `0` / `false` / `off` / `no`: all 4 sub-features OFF (baseline behavior).
//! - `1` / `true` / `yes` / `on` / `all`: enables all 4 sub-features (`zlib,bcpack,detile,scratch`).
//! - Comma-separated subset of `zlib`, `bcpack`, `detile`, `scratch` (e.g. `zlib,bcpack,detile`).
//!
//! Zlib inflation reuses the workspace's built-in `libdeflater` (`libdeflate` 1.26.1)
//! inside `victory-hle::modules::dstorage`.

use std::fmt;
use std::sync::OnceLock;

/// Individual sub-feature switches parsed from `VICTORY_DSTORAGE_FAST`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub zlib: bool,
    pub bcpack: bool,
    pub detile: bool,
    pub scratch: bool,
}

impl Flags {
    /// All four sub-features enabled.
    pub const fn all() -> Self {
        Self {
            zlib: true,
            bcpack: true,
            detile: true,
            scratch: true,
        }
    }

    /// Whether any sub-feature is enabled.
    #[inline]
    pub const fn any(self) -> bool {
        self.zlib || self.bcpack || self.detile || self.scratch
    }
}

impl fmt::Display for Flags {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.any() {
            return f.write_str("off");
        }
        let mut first = true;
        for (on, name) in [
            (self.zlib, "zlib"),
            (self.bcpack, "bcpack"),
            (self.detile, "detile"),
            (self.scratch, "scratch"),
        ] {
            if on {
                if !first {
                    f.write_str(",")?;
                }
                f.write_str(name)?;
                first = false;
            }
        }
        Ok(())
    }
}

/// Parses `VICTORY_DSTORAGE_FAST` into split sub-flags.
/// Strictly default-OFF (`Flags::default()`) when unset, empty, or unrecognized.
pub fn parse_env_flags(val: Option<&str>) -> Flags {
    let Some(raw) = val else {
        return Flags::default();
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Flags::default();
    }
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "0" | "false" | "no" | "off" => return Flags::default(),
        "1" | "true" | "yes" | "on" | "all" => return Flags::all(),
        _ => {}
    }
    let mut flags = Flags::default();
    for tok in lower.split(',') {
        match tok.trim() {
            "zlib" => flags.zlib = true,
            "bcpack" => flags.bcpack = true,
            "detile" => flags.detile = true,
            "scratch" => flags.scratch = true,
            "all" | "1" => flags = Flags::all(),
            _ => {}
        }
    }
    flags
}

/// Parses a boolean value for `VICTORY_DSTORAGE_FAST` (true if any sub-flag is enabled).
pub fn parse_env_value(val: Option<&str>) -> bool {
    parse_env_flags(val).any()
}

/// Parsed `VICTORY_DSTORAGE_FAST` sub-flags for this process (cached once).
#[inline]
pub fn flags() -> Flags {
    static FLAGS: OnceLock<Flags> = OnceLock::new();
    *FLAGS.get_or_init(|| {
        parse_env_flags(std::env::var("VICTORY_DSTORAGE_FAST").ok().as_deref())
    })
}

/// Whether any `VICTORY_DSTORAGE_FAST` sub-flag is enabled.
#[inline]
pub fn enabled() -> bool {
    flags().any()
}

/// Whether the `zlib` (`libdeflater`) fast-path is enabled.
#[inline]
pub fn zlib_enabled() -> bool {
    flags().zlib
}

/// Whether the `bcpack` fast-path is enabled.
#[inline]
pub fn bcpack_enabled() -> bool {
    flags().bcpack
}

/// Whether the `detile` (layout + walk-plan + SIMD detiler) fast-path is enabled.
#[inline]
pub fn detile_enabled() -> bool {
    flags().detile
}

/// Whether the OS-backed `scratch` fixed slab pool is enabled.
#[inline]
pub fn scratch_enabled() -> bool {
    flags().scratch
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_off_env_parsing() {
        assert_eq!(parse_env_flags(None), Flags::default());
        assert_eq!(parse_env_flags(Some("")), Flags::default());
        assert_eq!(parse_env_flags(Some("0")), Flags::default());
        assert_eq!(parse_env_flags(Some("false")), Flags::default());
        assert_eq!(parse_env_flags(Some("off")), Flags::default());
        assert_eq!(parse_env_flags(Some("bogus")), Flags::default());
        assert!(!parse_env_value(None));
        assert!(!parse_env_value(Some("0")));

        assert_eq!(parse_env_flags(Some("1")), Flags::all());
        assert_eq!(parse_env_flags(Some("all")), Flags::all());
        assert_eq!(parse_env_flags(Some(" TRUE ")), Flags::all());
        assert_eq!(parse_env_flags(Some("yes")), Flags::all());
        assert_eq!(parse_env_flags(Some("on")), Flags::all());

        let subset = parse_env_flags(Some("zlib, bcpack, detile"));
        assert!(subset.zlib && subset.bcpack && subset.detile && !subset.scratch);
        assert_eq!(subset.to_string(), "zlib,bcpack,detile");

        let scratch_only = parse_env_flags(Some("SCRATCH"));
        assert!(
            !scratch_only.zlib
                && !scratch_only.bcpack
                && !scratch_only.detile
                && scratch_only.scratch
        );
        assert_eq!(scratch_only.to_string(), "scratch");
    }
}
