//! Template library + plan capacity (kanban t_cf475ea4, spec A/E).
//!
//! `seed` holds the 27 lifecycle templates and the installer; `gate` holds the plan-rank, capacity
//! and AMBER refusals; `handlers` is the HTTP surface. Every door (console session, issued API key,
//! MCP) calls the same handlers.

pub mod gate;
pub mod handlers;
pub mod mcp;
pub mod packs;
pub mod seed;
