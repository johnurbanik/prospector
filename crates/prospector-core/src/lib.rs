//! Prospector Core: Self-contained unified neuro-symbolic decision, sensemaking,
//! and specification compiler engine.

pub mod brain;
pub mod decisions;
pub mod compilers;
pub mod domains;
pub mod elicitation;
pub mod epistemic;
pub mod joint;
pub mod models;
pub mod morphology;
pub mod numerical;
pub mod reasoning;
pub mod solvers;
pub mod workspace_solver;
pub use solvers::{calculation,menu};
