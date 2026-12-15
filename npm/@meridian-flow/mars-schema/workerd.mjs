// Entry for Cloudflare Workers (the `workerd` export condition). workerd has no URL to fetch the
// `.wasm` from, so the web build's default `init()` fails there; wrangler imports a `.wasm` file
// as a compiled WebAssembly.Module instead, which instantiates synchronously on import.
import module from "./web/mars_schema_wasm_bg.wasm";
import { initSync } from "./web/mars_schema_wasm.js";

initSync({ module });

export * from "./web/mars_schema_wasm.js";
