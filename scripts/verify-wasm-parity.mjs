// Exercise the separately loaded customer verifier against its native golden comparison.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { jsonModule } from "./wasm-call.mjs";

// Raw bytes; billing 0.17 took the verifier just past 1 MiB.
const BUDGET = Math.round(1.1 * 1024 * 1024);
const bytes = readFileSync(process.argv[2]);
assert.ok(
	bytes.length <= BUDGET,
	`verifier is ${bytes.length} bytes; budget ${BUDGET}`,
);
const call = await jsonModule(bytes);
const { replay, answer } = JSON.parse(
	readFileSync(
		new URL(
			"../tools/telco-wasm/tests/parity/verification.json",
			import.meta.url,
		),
		"utf8",
	),
);
const files = [
	"book.toml",
	"plans/glasfaser-1000.toml",
	"plans/glasfaser-2000.toml",
].map((name) => ({
	name,
	text: readFileSync(
		new URL("../pricebooks/example-fibre/" + name, import.meta.url),
		"utf8",
	),
}));
const req = { op: "verify", replay, books: { "example-fibre@2026-11": files } };
const check = () => JSON.parse(call(JSON.stringify(req))).ok;
assert.deepEqual(check(), answer.ok);
replay.expected.lines[0].amount = "0.01";
assert.equal(check().lines[0].matches, false);
replay.facts.books["example-fibre@2026-11"] = "sha256:changed";
assert.equal(check().status, "changed-book");
req.books = {};
assert.equal(check().status, "missing-book");
replay.format = "future";
assert.equal(check().status, "unsupported");
console.log(
	`Verified the sealed bill, modified line, hashes and format in WebAssembly · ${(bytes.length / 1024).toFixed(0)} KiB`,
);
