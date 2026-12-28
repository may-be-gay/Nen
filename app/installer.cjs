// Reuse the Windows upgrade path. The installer packages a native Rust payload.
const fs = require("node:fs");
const path = require("node:path");
const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const modules = path.join(__dirname, "packaging", "node_modules");
const target = path.join(__dirname, "target");
const output = path.join(target, "installer");
process.env.ELECTRON_BUILDER_CACHE = path.join(target, "builder-cache");
process.env.CSC_IDENTITY_AUTO_DISCOVERY = "false";
const { build, Platform, Arch } = require(path.join(modules, "electron-builder"));
const { NtExecutable, NtExecutableResource, Resource, Data } = require(path.join(modules, "resedit"));
const { name, author } = require("./packaging/package.json");
const desktop = { appId: "app.nen.desktop", productName: "Nen" };
const icon = path.join(__dirname, "assets", "nen.ico");
const projectDir = path.join(target, "installer-project");
const payload = path.join(projectDir, "payload");
const commit = execFileSync("git", ["rev-parse", "--verify", "HEAD"], {
  cwd: __dirname, encoding: "utf8", windowsHide: true
}).trim();
assert.match(commit, /^[0-9a-f]{40}$/);
if (process.env.GITHUB_SHA) assert.equal(process.env.GITHUB_SHA, commit, "Wrong Git checkout");
const official = process.env.GITHUB_ACTIONS === "true"
  && process.env.GITHUB_REPOSITORY === "may-be-gay/Nen"
  && process.env.GITHUB_REF === "refs/heads/main"
  && process.env.GITHUB_WORKFLOW_REF?.startsWith("may-be-gay/Nen/.github/workflows/development.yml@");
const run = official ? Number(process.env.GITHUB_RUN_NUMBER) : 0;
assert.ok(!official || (process.env.GITHUB_SHA && Number.isSafeInteger(run) && run > 0));
const short = commit.slice(0, 7);
const label = "Build " + short + (run ? "" : " (local)");
// Only old update clients and packaging tools need a valid SemVer string.
const version = "0.0.0-g" + short;
const setupName = "Nen-Setup.exe";
const stamp = "Nen Rust " + commit + " " + run;
// PE version resources also have four unsigned 16-bit fields.
const numeric = commit.slice(0, 16).match(/.{4}/g).map(s => parseInt(s, 16)).join(".");
const built = new Date().toISOString().replace(/\.\d{3}Z$/, "Z");
const manifest = { version, commit, run, built, runtime: "rust", installer: setupName };

// The prepackaged mode of electron-builder does not add Windows resources.
function brand(exePath) {
  const binary = fs.readFileSync(exePath);
  assert.ok(binary.includes(Buffer.from(commit)), "Rebuild Nen.exe from the current commit before packaging.");
  const exe = NtExecutable.from(binary);
  const res = NtExecutableResource.from(exe);
  const icons = Data.IconFile.from(fs.readFileSync(icon)).icons;
  Resource.IconGroupEntry.replaceIconsForResource(res.entries, 1, 1033, icons.map(i => i.data));
  const info = Resource.VersionInfo.create(1033, { fileType: 1, fileOS: 0x40004 }, [{
    lang: 1033, codepage: 1200,
    values: { FileDescription: desktop.productName, ProductName: desktop.productName,
      OriginalFilename: "Nen.exe", CompanyName: author, InternalName: "Nen" }
  }]);
  info.setFileVersion(numeric, 1033);
  info.setProductVersion(numeric, 1033);
  info.setStringValues({ lang: 1033, codepage: 1200 }, {
    FileVersion: label, ProductVersion: label, Comments: stamp
  });
  info.outputToResourceEntries(res.entries);
  res.outputResource(exe);
  fs.writeFileSync(exePath, Buffer.from(exe.generate()));
}

async function pack() {
  assert.equal(desktop.appId, "app.nen.desktop");
  assert.equal(desktop.productName, "Nen");
  fs.mkdirSync(payload, { recursive: true });
  fs.writeFileSync(path.join(projectDir, "package.json"), JSON.stringify({ name, version, description: desktop.productName, author }));
  // Older builds left these generated copies in the staging directory.
  for (const file of ["README.md", "WATCH-ORDER.md", "WATCH-TOGETHER.md", "EDITED-EPISODES.md", "PACKAGING.md", "rqbit-LICENSE.txt"])
    fs.rmSync(path.join(payload, file), { force: true });
  // Only include release files.
  const inputs = {
    "Nen.exe": path.join(target, "release", "nen-desktop.exe"),
    "mpv.exe": process.argv[2],
    "rqbit.exe": path.join(target, "rqbit.exe"),
    "ffmpeg.exe": path.join(target, "media", "ffmpeg.exe"),
    "ffprobe.exe": path.join(target, "media", "ffprobe.exe")
  };
  const files = Object.keys(inputs);
  for (const file of files)
    fs.copyFileSync(inputs[file], path.join(payload, file));
  brand(path.join(payload, "Nen.exe"));
  // Keep the notices intact without changing the repository's MIT license.
  const nen = fs.readFileSync(path.join(__dirname, "..", "LICENSE"), "utf8");
  const rqbit = fs.readFileSync(path.join(target, "rqbit-9.1.0", "LICENSE"), "utf8");
  const ffmpeg = fs.readFileSync(path.join(target, "media", "COPYING.LGPLv2.1"), "utf8");
  fs.writeFileSync(path.join(payload, "LICENSE"),
    nen + "\n\nrqbit 9.1.0 (modified for Nen)\n\n" + rqbit +
    "\n\nFFmpeg 9.1 (ffmpeg, ffprobe), LGPL 2.1 or later\nhttps://ffmpeg.org/releases/ffmpeg-9.1.tar.xz\n\n" + ffmpeg);
  fs.writeFileSync(path.join(payload, "installed.txt"), JSON.stringify(manifest));
  assert.deepEqual(fs.readdirSync(payload).sort(), [...files, "LICENSE", "installed.txt"].sort());
  // NSIS can reuse an archive left by a failed build of the same version.
  // It may contain an older Nen.exe even when the staged files have changed.
  const archive = `${name}-${version}-x64.nsis.7z`;
  assert.equal(path.basename(archive), archive);
  fs.rmSync(path.join(projectDir, "nsis", archive), { force: true });
  await build({
    projectDir,
    prepackaged: payload,
    targets: Platform.WINDOWS.createTarget("nsis", Arch.x64),
    publish: "never",
    // Set the visible Windows version at compile time. Editing an NSIS
    // executable after packaging can break its embedded archive or signature.
    effectiveOptionComputed: ([defines, commands]) => {
      assert.equal(defines.APP_ID, desktop.appId);
      defines.VERSION = label;
      defines.NEN_ACCOUNT_UPGRADE = path.join(__dirname, "packaging", "upgrade-accounts.cjs");
      commands.VIProductVersion = numeric;
      commands.VIAddVersionKey = commands.VIAddVersionKey
        .filter(k => !/ (ProductVersion|FileVersion) /.test(k))
        .concat([`/LANG=1033 ProductVersion "${label}"`, `/LANG=1033 FileVersion "${label}"`,
          `/LANG=1033 Comments "${stamp}"`]);
      return false;
    },
    config: {
      appId: desktop.appId,
      productName: desktop.productName,
      protocols: [{ name: "Nen Discord invites", schemes: ["discord-1553060136417759366"] }],
      // Prepackaged NSIS still requires a version hint. No Electron runtime is installed.
      electronVersion: "44.4.5",
      directories: { output: path.join(projectDir, "nsis") },
      win: { icon },
      nsis: {
        oneClick: true,
        perMachine: false,
        allowElevation: false,
        artifactName: setupName,
        uninstallDisplayName: desktop.productName,
        include: path.join(__dirname, "packaging", "installer.nsh"),
        packElevateHelper: false,
        runAfterFinish: true,
        differentialPackage: false,
        deleteAppDataOnUninstall: false
      }
    }
  });
  fs.mkdirSync(output, { recursive: true });
  const setup = path.join(output, setupName);
  const staged = path.join(projectDir, "nsis", setupName);
  // The updater reads only the first 128 KiB to identify a new build.
  const header = Buffer.alloc(128 * 1024);
  const fd = fs.openSync(staged, "r");
  try {
    assert.equal(fs.readSync(fd, header), header.length, "Incomplete Windows installer");
  } finally {
    fs.closeSync(fd);
  }
  assert.equal(header.readUInt16LE(), 0x5a4d, "Invalid Windows installer");
  const text = header.toString("utf16le");
  assert.ok(text.includes(stamp + "\0"), "Missing installer build stamp");
  assert.equal(text.indexOf("Nen Rust "), text.lastIndexOf("Nen Rust "), "Ambiguous installer build stamp");
  fs.renameSync(staged, setup);
  // The installed Electron app requires this exact name *inside* its update
  // archive. The one public installer always has the stable name above.
  const legacy = { ...manifest, installer: `Nen-Setup-${version}.exe` };
  fs.writeFileSync(path.join(projectDir, "development.json"), JSON.stringify(legacy));
  if (official) {
    // One file on disk, two names. Only the compatibility archive uses this link.
    const link = path.join(projectDir, legacy.installer);
    fs.rmSync(link, { force: true });
    fs.linkSync(setup, link);
  }
  console.log(setup);
}

pack().catch(error => { console.error(error); process.exitCode = 1; });
