//! One frame's D3D12 work recorded and run again, to find out what it costs
//! the card and to try changes on it in seconds.
//!
//! [`record`] hooks the host's D3D12 objects (`hook`) and keeps what a frame
//! needs; `snap` writes one frame down; [`play`] runs it. `wire` is what a
//! capture holds, `pso` pipeline descriptions, `states` the states textures
//! are in, `edit` the experiments, `gpu` helpers; [`sleep`] holds the
//! title's long sleeps while a capture holds the frame.

mod edit;
mod gpu;
// `crate::hook`: also used without the recorder (`framegen::edge`).
use crate::hook;
pub mod play;
mod pso;
pub mod record;
pub mod sleep;
mod snap;
mod states;
mod wire;
