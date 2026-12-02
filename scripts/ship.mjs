#!/usr/bin/env node
/**
 * Một lệnh phát hành trọn gói: tăng version → test → commit → push → build có ký → GitHub Release.
 *
 *   node scripts/ship.mjs --patch --notes-file notes.txt
 *   node scripts/ship.mjs --minor --notes "Một dòng" --message "feat: ..."
 *
 * Các bước (bỏ bước nào thì truyền cờ tương ứng):
 *   1. Tăng version: --major / --minor / --patch (mặc định) hoặc --version 0.9.0.
 *      Cập nhật src-tauri/tauri.conf.json, package.json, package-lock.json, src-tauri/Cargo.toml,
 *      rồi `cargo check` để đồng bộ Cargo.lock.
 *   2. Test: `cargo test`, `npm test`, `npx tsc --noEmit` (bỏ bằng --skip-tests).
 *   3. Commit + push `main` (bỏ push bằng --no-push; commit message mặc định "v<version>", đổi bằng --message).
 *   4. `node scripts/release.mjs` — build có ký (key ở ~/.tauri/devstation.key) + tạo GitHub Release
 *      (token ở GITHUB_TOKEN hoặc ~/.tauri/github-token). Bỏ build bằng --skip-build.
 *
 * KHÔNG commit gì ngoài các file version + thay đổi đã có. Key/token đọc từ ~/.tauri (ngoài repo).
 */
import { execFileSync, execSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const argv = process.argv.slice(2);
const flag = (name) => {
  const i = argv.indexOf(name);
  return i >= 0 ? argv[i + 1] : undefined;
};
const has = (name) => argv.includes(name);

const run = (cmd, opts = {}) => execSync(cmd, { cwd: root, stdio: "inherit", ...opts });

const confPath = join(root, "src-tauri/tauri.conf.json");
const pkgPath = join(root, "package.json");
const lockPath = join(root, "package-lock.json");
const cargoPath = join(root, "src-tauri/Cargo.toml");

const conf = JSON.parse(readFileSync(confPath, "utf8"));
const cur = conf.version;
const bump = (v, kind) => {
  const [a, b, c] = v.split(".").map(Number);
  if (kind === "major") return `${a + 1}.0.0`;
  if (kind === "minor") return `${a}.${b + 1}.0`;
  return `${a}.${b}.${c + 1}`;
};
const next = flag("--version") ?? bump(cur, has("--major") ? "major" : has("--minor") ? "minor" : "patch");
if (!/^\d+\.\d+\.\d+$/.test(next) || next === cur) {
  console.error(`✗ Version không hợp lệ (đang là ${cur}): ${next}`);
  process.exit(1);
}

const branch = execFileSync("git", ["rev-parse", "--abbrev-ref", "HEAD"], { cwd: root, encoding: "utf8" }).trim();
if (branch !== "main") {
  console.error(`✗ Đang ở nhánh "${branch}" — chỉ phát hành từ main.`);
  process.exit(1);
}

// 1. Tăng version.
console.log(`▶ Tăng version ${cur} → ${next}`);
const repl = (file, from, to) => writeFileSync(file, readFileSync(file, "utf8").replace(from, to));
repl(confPath, new RegExp(`"version": "${cur}"`), `"version": "${next}"`);
repl(pkgPath, new RegExp(`"version": "${cur}"`), `"version": "${next}"`);
repl(lockPath, new RegExp(`"version": "${cur}"`, "g"), `"version": "${next}"`);
repl(cargoPath, new RegExp(`^version = "${cur}"`, "m"), `version = "${next}"`);
run("cargo check --quiet", { cwd: join(root, "src-tauri") }); // đồng bộ Cargo.lock

// 2. Test.
if (!has("--skip-tests")) {
  console.log("▶ Test …");
  run("cargo test --quiet", { cwd: join(root, "src-tauri") });
  run("npm test");
  run("npx tsc --noEmit -p .");
} else {
  console.log("⚠ Bỏ qua test (--skip-tests)");
}

// 3. Commit + push.
const message = flag("--message") ?? `v${next}`;
const git = (...a) => execFileSync("git", a, { cwd: root, stdio: "inherit" });
git("add", "-A");
git("commit", "-q", "-m", message);
if (!has("--no-push")) git("push", "origin", "main");

// 4. Build có ký + GitHub Release (script release.mjs đã có sẵn).
const notesFile = flag("--notes-file");
const args = ["scripts/release.mjs"];
if (notesFile) args.push("--notes-file", resolve(notesFile));
else if (flag("--notes")) args.push("--notes", flag("--notes"));
if (has("--skip-build")) args.push("--skip-build");
// execFileSync: truyền thẳng từng đối số (ghi chú có dấu cách / dấu nháy không bị shell tách).
execFileSync(process.execPath, args, { cwd: root, stdio: "inherit" });

// Nhắc nhẹ về key/token khi thiếu (release.mjs đã tự báo lỗi / hướng dẫn upload tay).
const key = process.env.TAURI_SIGNING_PRIVATE_KEY_PATH ?? join(homedir(), ".tauri", "devstation.key");
if (!existsSync(key)) {
  console.log("\n⚠ Lưu ý: cần ~/.tauri/devstation.key để build có ký (máy đã cài mới nhận update).");
}
