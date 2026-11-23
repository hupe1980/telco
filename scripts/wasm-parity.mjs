// The parity lane's WebAssembly half: run the playground's module over the committed
// requests and compare every answer, byte for byte, with what the native build gave
// (crates/telco-wasm/tests/parity). Also holds the size budget.
//
//   node scripts/wasm-parity.mjs site/static/playground/telco.wasm
import { readFileSync } from "node:fs";

const [wasmPath] = process.argv.slice(2);
const BUDGET = 1024 * 1024;
const bytes = readFileSync(wasmPath);
if (bytes.length > BUDGET) {
  console.error(`✗ ${wasmPath} is ${bytes.length} bytes, over the 1 MiB budget`);
  process.exit(1);
}
const { instance } = await WebAssembly.instantiate(bytes, {});
const { memory, tw_alloc, tw_free, tw_call } = instance.exports;
const enc = new TextEncoder();
const dec = new TextDecoder();

function call(request) {
  const input = enc.encode(request);
  const ptr = tw_alloc(input.length);
  new Uint8Array(memory.buffer, ptr, input.length).set(input);
  const packed = tw_call(ptr, input.length);
  tw_free(ptr, input.length);
  const outPtr = Number(packed >> 32n);
  const outLen = Number(packed & 0xffffffffn);
  const text = dec.decode(new Uint8Array(memory.buffer, outPtr, outLen));
  tw_free(outPtr, outLen);
  return text;
}

const dir = new URL("../crates/telco-wasm/tests/parity/", import.meta.url);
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
