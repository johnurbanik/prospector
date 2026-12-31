//! Self-contained unified neuro-symbolic solver kernels (zero external C++/Python deps).
//!
//! - Kernel 1 (constraint & feasibility): [`constraint_store`], [`quickxplain`].
//! - Kernel 2 (epistemic & elicitation): [`min_kl`], [`simplex`], [`eig`], [`outranking`].
//! - Kernel 3 (graph & temporal): [`dsm`], [`stnu`].

pub mod calculation;
pub mod constraint_store;
pub mod dsm;
pub mod dynamics;
pub mod eig;
pub mod expr_parse;
pub mod menu;
pub mod min_kl;
pub mod models_disc;
pub mod outranking;
pub mod quickxplain;
pub mod simplex;
pub mod stnu;
pub mod tail_bounds;
