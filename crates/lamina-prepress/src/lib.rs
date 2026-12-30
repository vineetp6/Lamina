//! lamina-prepress: headless prepress tools (Req 40).
//!
//! - [`ink`]: separations, overprint preview, total area coverage (TAC) and its heat map.
//! - [`preflight`]: independent Preflight rules producing `{rule, severity, node, message}`.
//! - [`package`]: folder or zip package with linked files, fonts and a report.

pub mod ink;
pub mod package;
pub mod preflight;

pub use ink::{
    composite_overprint, heatmap_rgba, is_registration, is_rich_black, preview_rgba, separate, tac_heatmap,
    tac_percent, InkValues, OverprintObject, PrepressError, Separations, SpotCoverage, SpotPlane, TacHeatmap,
    DEFAULT_TAC_LIMIT,
};
pub use package::{
    embedding_forbidden, package_to_folder, package_to_folder_with, package_to_folder_with_extras, package_to_zip,
    package_to_zip_with, package_to_zip_with_extras, FontSkip, PackageError, PackageReport,
};
pub use preflight::{
    default_rules, run_preflight, Issue, PreflightContext, PreflightOptions, PreflightRule, Severity, SpotSwatch,
};
