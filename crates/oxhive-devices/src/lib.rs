//! What the VM manager, which has no privileges, cannot do by itself: find the devices of the node
//! that a machine could have, take them from the node and hand them over open. What the node uses
//! is refused, and what a machine leaves goes back to the node. The design is in docs/DEVICES.md.

pub mod client;
pub mod proto;

#[cfg(unix)]
pub mod give;
#[cfg(unix)]
pub mod pci;
#[cfg(unix)]
pub mod serve;
#[cfg(unix)]
pub mod usb;
