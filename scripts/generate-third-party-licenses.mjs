import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import {
  existsSync,
  readFileSync,
  readdirSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const scriptDirectory = dirname(fileURLToPath(import.meta.url));
const repositoryRoot = resolve(scriptDirectory, "..");
const desktopRoot = join(repositoryRoot, "apps", "desktop");
const target = process.argv[2] || "x86_64-pc-windows-msvc";
const outputPath = resolve(
  repositoryRoot,
  process.argv[3] || join("licenses", "DEPENDENCY-LICENSES.txt"),
);
const frontendDependencyRoot = resolve(process.argv[4] || desktopRoot);
const licenseFilePattern = /^(licen[cs]e|copying|notice|copyright)([._-].*)?$/i;
const maximumLicenseBytes = 1024 * 1024;

function readJson(path) {
  return JSON.parse(readFileSync(path, "utf8"));
}

function normalizeText(path) {
  const bytes = readFileSync(path);
  if (bytes.length === 0 || bytes.length > maximumLicenseBytes) {
    throw new Error(`License file has an invalid size: ${path}`);
  }
  const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  return `${text.replace(/\r\n/g, "\n").trimEnd()}\n`;
}

function findLicenseFiles(packageRoot, explicitLicenseFile) {
  const files = new Set();
  if (explicitLicenseFile) {
    const explicitPath = resolve(packageRoot, explicitLicenseFile);
    if (!existsSync(explicitPath) || !statSync(explicitPath).isFile()) {
      throw new Error(`Declared license file is missing: ${explicitPath}`);
    }
    files.add(explicitPath);
  }
  for (const entry of readdirSync(packageRoot, { withFileTypes: true })) {
    if (entry.isFile() && licenseFilePattern.test(entry.name)) {
      files.add(join(packageRoot, entry.name));
    }
  }
  return [...files].sort((left, right) => left.localeCompare(right, "en"));
}

function addLicenseDocuments(documents, packageId, packageRoot, files) {
  for (const path of files) {
    const text = normalizeText(path);
    const hash = createHash("sha256").update(text).digest("hex");
    const existing = documents.get(hash) || {
      packages: new Set(),
      sourceNames: new Set(),
      text,
    };
    existing.packages.add(packageId);
    existing.sourceNames.add(path.slice(packageRoot.length + 1).replaceAll("\\", "/"));
    documents.set(hash, existing);
  }
}

function collectCargoPackages(documents) {
  const metadata = JSON.parse(
    execFileSync(
      "cargo",
      [
        "metadata",
        "--locked",
        "--format-version",
        "1",
        "--filter-platform",
        target,
      ],
      { cwd: repositoryRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
    ),
  );
  const releaseRoots = new Set(["shiyong-desktop", "shiyong-windows-launcher"]);
  const rootIds = metadata.packages
    .filter((entry) => releaseRoots.has(entry.name))
    .map((entry) => entry.id);
  if (rootIds.length !== releaseRoots.size) {
    throw new Error("Could not locate both Windows release packages in cargo metadata.");
  }

  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const reachable = new Set();
  const pending = [...rootIds];
  while (pending.length > 0) {
    const packageId = pending.pop();
    if (reachable.has(packageId)) continue;
    reachable.add(packageId);
    const node = nodes.get(packageId);
    if (!node) throw new Error(`Cargo resolve node is missing: ${packageId}`);
    pending.push(...node.dependencies);
  }

  return metadata.packages
    .filter((entry) => reachable.has(entry.id) && entry.source)
    .map((entry) => {
      const packageRoot = dirname(entry.manifest_path);
      const packageId = `cargo:${entry.name}@${entry.version}`;
      const files = findLicenseFiles(packageRoot, entry.license_file);
      if (!entry.license && files.length === 0) {
        throw new Error(`No license evidence found for ${packageId}.`);
      }
      addLicenseDocuments(documents, packageId, packageRoot, files);
      return {
        ecosystem: "cargo",
        name: entry.name,
        version: entry.version,
        license: entry.license || "SEE LICENSE FILE",
      };
    })
    .sort(comparePackages);
}

function collectNpmPackages(documents) {
  const lock = readJson(join(frontendDependencyRoot, "package-lock.json"));
  return Object.entries(lock.packages || {})
    .filter(([relativePath, entry]) => relativePath && !entry.dev)
    .map(([relativePath, entry]) => {
      const packageRoot = resolve(frontendDependencyRoot, relativePath);
      const manifestPath = join(packageRoot, "package.json");
      if (!existsSync(manifestPath)) {
        throw new Error(`Production npm package is not installed: ${relativePath}`);
      }
      const manifest = readJson(manifestPath);
      const name = manifest.name || relativePath;
      const version = entry.version || manifest.version;
      const license = entry.license || manifest.license;
      const packageId = `npm:${name}@${version}`;
      const files = findLicenseFiles(packageRoot, manifest.licenseFile);
      if (!license && files.length === 0) {
        throw new Error(`No license evidence found for ${packageId}.`);
      }
      addLicenseDocuments(documents, packageId, packageRoot, files);
      return {
        ecosystem: "npm",
        name,
        version,
        license: typeof license === "string" ? license : JSON.stringify(license),
      };
    })
    .sort(comparePackages);
}

function comparePackages(left, right) {
  return (
    left.name.localeCompare(right.name, "en") ||
    left.version.localeCompare(right.version, "en")
  );
}

function formatInventory(title, packages) {
  const lines = [`${title} (${packages.length})`, "-".repeat(80)];
  for (const entry of packages) {
    lines.push(`${entry.name} ${entry.version} | ${entry.license}`);
  }
  return lines.join("\n");
}

function formatDocuments(documents) {
  const entries = [...documents.entries()].sort(([left], [right]) =>
    left.localeCompare(right, "en"),
  );
  return entries
    .map(([hash, entry], index) => {
      const packages = [...entry.packages].sort((left, right) =>
        left.localeCompare(right, "en"),
      );
      const sourceNames = [...entry.sourceNames].sort((left, right) =>
        left.localeCompare(right, "en"),
      );
      return [
        `LICENSE DOCUMENT ${index + 1}`,
        "=".repeat(80),
        `SHA-256: ${hash}`,
        `Applies to: ${packages.join(", ")}`,
        `Source filenames: ${sourceNames.join(", ")}`,
        "",
        entry.text.trimEnd(),
      ].join("\n");
    })
    .join("\n\n");
}

const documents = new Map();
const cargoPackages = collectCargoPackages(documents);
const npmPackages = collectNpmPackages(documents);
const output = [
  "Shiyong Third-Party Dependency Licenses",
  "=".repeat(80),
  "",
  "This deterministic report is generated from Cargo.lock, cargo metadata and",
  "apps/desktop/package-lock.json for the Windows release. Do not edit it by hand.",
  "Workspace-owned proprietary packages are intentionally excluded.",
  "",
  `Target: ${target}`,
  "",
  formatInventory("RUST DEPENDENCY INVENTORY", cargoPackages),
  "",
  formatInventory("FRONTEND PRODUCTION DEPENDENCY INVENTORY", npmPackages),
  "",
  "LICENSE TEXTS",
  "#".repeat(80),
  "",
  formatDocuments(documents),
  "",
].join("\n");

writeFileSync(outputPath, output, "utf8");
console.log(
  `Generated ${outputPath} for ${cargoPackages.length} Rust and ${npmPackages.length} frontend dependencies (${documents.size} unique license documents).`,
);
