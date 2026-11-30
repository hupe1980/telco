// The parity lane's WebAssembly half: run the playground's module over the committed
// requests and compare every answer, byte for byte, with what the native build gave
// (tools/telco-wasm/tests/parity). Also holds the size budget.
//
//   node scripts/wasm-parity.mjs site/static/playground/telco.wasm
import { jsonModule } from "./wasm-call.mjs";
import { readFileSync } from "node:fs";

const [wasmPath] = process.argv.slice(2);
const BUDGET = 1024 * 1024;
const bytes = readFileSync(wasmPath);
if (bytes.length > BUDGET) {
  console.error(`✗ ${wasmPath} is ${bytes.length} bytes, over the 1 MiB budget`);
  process.exit(1);
}
const call = await jsonModule(bytes);

const dir = new URL("../tools/telco-wasm/tests/parity/", import.meta.url);
const lines = (f) => readFileSync(new URL(f, dir), "utf8").split("\n").filter(Boolean);
const requests = lines("requests.jsonl");
const answers = lines("answers.jsonl");
let failed = 0;
requests.forEach((r, i) => {
  const got = call(r);
  if (got !== answers[i]) {
    failed += 1;
    console.error(`✗ request ${i + 1}: the module answered differently\n  native ${answers[i].slice(0, 200)}\n  wasm   ${got.slice(0, 200)}`);
  }
});
if (failed) process.exit(1);
console.log(`✓ ${requests.length} requests, the same bytes natively and in WebAssembly · ${(bytes.length / 1024).toFixed(0)} KiB`);
