//! Finding and reading plugins: the catalog, the scanner child, and what every format checks
//! in what a plugin says about itself.

mod catalog;
mod child;
mod describe;
mod line;

pub use catalog::{ScanRequest, load_catalog, scan};
pub use child::{SCAN_FLAG, run_scan_child};
pub(crate) use describe::{
    MAX_FEATURES, MAX_PARAMS, MAX_PLUGINS, MAX_PORTS, Ports, clean, role_of_ports,
};
pub(crate) use line::{ChildResult, ScanLine};
