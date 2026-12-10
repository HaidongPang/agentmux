//! Transport-independent management and durable agent session supervision.
mod application;
mod intake;
mod member;
mod messaging;
mod observation;
mod session;
mod tree;
mod work;
mod workspace;

use agentmux_core::{api as contract, management};

pub use application::Application;
pub use intake::Subscription;
pub use member::MemberTools;
