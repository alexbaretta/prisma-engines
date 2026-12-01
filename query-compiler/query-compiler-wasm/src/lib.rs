pub mod compiler;
pub mod params;

use wasm_bindgen::prelude::wasm_bindgen;

/// Fork-only features of this query compiler, checked by the Prisma Lossless
/// TypeScript side before it relies on them. Each feature adds its name here.
pub const QUERY_COMPILER_FORK_CAPABILITIES: &[&str] = &[];

/// Returns the Prisma Lossless fork identity of this query compiler as JSON.
#[wasm_bindgen(js_name = forkIdentity)]
pub fn fork_identity() -> String {
    fork_identity::ForkIdentity::new("query-compiler", env!("GIT_HASH"), QUERY_COMPILER_FORK_CAPABILITIES).to_json()
}
