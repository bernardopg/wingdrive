const target = process.env.TAURI_ENV_TARGET_TRIPLE || process.env.CARGO_BUILD_TARGET;
const release = process.argv.includes("--release");

// One feature graph lets the daemon and CLI reuse the same wing-core build.
const command = [
	"cargo", "build", "--locked", "--manifest-path", "../../Cargo.toml",
	"--bin", "wing-daemon", "--bin", "wing", "--bin", "wing-elevate",
	"--features", "wing-core/ffmpeg,wing-core/heif",
];
if (release) command.push("--release");
if (target) command.push("--target", target);
const code = await Bun.spawn(command, { stdout: "inherit", stderr: "inherit" }).exited;
if (code !== 0) process.exit(code);
