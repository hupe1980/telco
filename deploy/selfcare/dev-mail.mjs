// Development mail sink. Each acknowledged envelope survives a container restart.
import { randomUUID, timingSafeEqual, createHash } from "node:crypto";
import { link, mkdir, open, readFile, unlink } from "node:fs/promises";
import { createServer } from "node:http";
import { join } from "node:path";

const dir = "/home/node/outbox";
const digest = value => createHash("sha256").update(value).digest();
const token = process.env.TELCO_CONFIRMATION_TOKEN;
if (!token || token.length < 16) throw Error("Configure the local delivery credential.");
await mkdir(dir, { recursive: true, mode: 0o700 });

createServer(async (req, res) => {
  const finish = (status, body = "") => {
    res.writeHead(status, { "Content-Type": "application/json", "Cache-Control": "no-store" });
    res.end(body);
  };
  if (req.url !== "/deliver" || req.method !== "POST") return finish(404);
  if (!timingSafeEqual(digest(req.headers.authorization ?? ""), digest("Bearer " + token))) return finish(403);
  let temporary;
  try {
    const chunks = [];
    let bytes = 0;
    for await (const chunk of req) {
      bytes += chunk.length;
      if (bytes > 65536) return finish(413);
      chunks.push(chunk);
    }
    let envelope;
    try { envelope = JSON.parse(Buffer.concat(chunks).toString()); } catch { return finish(400); }
    if (!envelope || typeof envelope !== "object") return finish(422);
    const { id, to, subject, text } = envelope;
    if (!/^[\da-f]{8}(-[\da-f]{4}){3}-[\da-f]{12}$/i.test(id ?? "") ||
        id !== req.headers["idempotency-key"] ||
        ![to, subject, text].every(v => typeof v === "string" && v.trim())) return finish(422);
    const saved = JSON.stringify({ id, to, subject, text }) + "\n";
    const destination = join(dir, id + ".json");
    temporary = join(dir, "." + randomUUID());
    const file = await open(temporary, "wx", 0o600);
    try { await file.writeFile(saved); await file.sync(); } finally { await file.close(); }
    try { await link(temporary, destination); } catch (err) {
      if (err.code !== "EEXIST") throw err;
      if (await readFile(destination, "utf8") !== saved) return finish(409);
    }
    const directory = await open(dir, "r");
    try { await directory.sync(); } finally { await directory.close(); }
    return finish(200, JSON.stringify({ reference: "local-" + id }));
  } catch {
    return finish(503);
  } finally {
    if (temporary) await unlink(temporary).catch(() => {});
  }
}).listen(8080);
