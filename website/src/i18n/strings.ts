// Copy for every marketing page, in English and Brazilian Portuguese.
// Docs pages live in src/content/docs/<lang>/ instead.

export type Lang = "en" | "pt";

export const LANGS: Lang[] = ["en", "pt"];

/** Prefixes a site path with the locale segment (English has none). */
export function href(lang: Lang, path: string): string {
	const clean = path.startsWith("/") ? path : `/${path}`;
	if (lang === "en") return clean;
	return clean === "/" ? "/pt/" : `/pt${clean}`;
}

/** Returns the same page in the other language. */
export function swapLang(pathname: string, to: Lang): string {
	const base = pathname.replace(/^\/pt(\/|$)/, "/");
	return href(to, base);
}

export const REPO = "https://github.com/bernardopg/wingdrive";
export const RELEASES = `${REPO}/releases`;
export const SPONSOR = "https://github.com/sponsors/bernardopg";
export const DISCORD = "https://discord.gg/n8uwvrYMCh";
export const AUR = "https://aur.archlinux.org/packages/wingdrive-bin/";
export const DOCKER = "ghcr.io/bernardopg/wingdrive/server";

const en = {
	benchmarks: "How we measure indexing, search and file copies",
	meta: {
		title: "WingDrive — Every drive you own, in one fast file manager",
		description:
			"WingDrive is a local-first, open-source file manager that indexes your folders, external drives and cloud volumes into one fast library. No account, no telemetry.",
	},
	nav: {
		blog: "Blog",
		features: "Features",
		why: "Why WingDrive",
		docs: "Docs",
		adapters: "Adapters",
		download: "Download",
		about: "About",
		changelog: "Changelog",
		github: "GitHub",
		skip: "Skip to content",
		menu: "Menu",
		lang: "Português",
	},
	hero: {
		// {v} is the latest release (major.minor), filled at build time.
		badge: "{v} is out · Signed updates",
		title1: "Every drive you own,",
		title2: "in one fast file manager.",
		lead: "WingDrive indexes your folders, external drives and cloud volumes into one library. Files stay where they are; the index makes them fast to browse, search and recognize across your own devices.",
		ctaDownload: "Download for",
		ctaDocs: "Read the docs",
		meta: ["Open source · Apache-2.0", "No account", "No telemetry"],
	},
	strip: {
		title: "Built on a modern, auditable stack",
		items: ["Rust", "Tokio", "SQLite", "Iroh / QUIC", "BLAKE3", "OpenDAL", "Tauri 2", "React 19"],
	},
	universe: {
		eyebrow: "One library",
		title: "Your SSD, your HDD, your USB stick and your clouds, in one view.",
		lead: "Add a folder, plug in a drive or connect a bucket. WingDrive indexes it into the same virtual filesystem, so search, tags and previews work the same everywhere. Drag to spin the scene.",
		labels: { ssd: "Internal SSD", hdd: "External HDD", usb: "USB stick", nas: "Home server", cloud: "Cloud volumes" },
		stats: [
			{ k: "40+", v: "cloud services through OpenDAL" },
			{ k: "58 KB", v: "read to identify a 10 GB file" },
			{ k: "0", v: "bytes of telemetry" },
		],
	},
	features: {
		eyebrow: "Features",
		title: "Everything a file manager should do. Then some.",
		lead: "WingDrive aims to replace Dolphin, Nautilus or Yazi as your default file manager on Linux, and it already covers a full day of work.",
		items: [
			{ icon: "search", t: "Find it in seconds", d: "Search refines by kind, extension, size, date and hidden files, with counts over the whole result, not just the first page." },
			{ icon: "views", t: "See folders your way", d: "Grid, list, columns, media and size views, sections by kind or date, and Quick Preview for images, video, audio, PDF, text and code." },
			{ icon: "terminal", t: "Work where your code lives", d: "Git emblems on files and folders, expandable folders in the list, dual-pane Explorer (F3) and a terminal docked under the view (F4)." },
			{ icon: "undo", t: "Undo that means it", d: "Copy, overwrite, move and trash are journaled. Ctrl+Z reverses them, and anything that changed since is left alone." },
			{ icon: "box", t: "The full toolbox", d: "Copy To and Move To, compress and extract, templates, Dolphin service menus, permissions and SHA-256 checksums." },
			{ icon: "shield", t: "Guarded operations", d: "Copies preflight space and conflicts and never write into their own source. Secure delete refuses copy-on-write filesystems." },
			{ icon: "linux", t: "Feels native on Linux", d: "Opens folders for xdg-open and “Show in folder”, starts with your session and lives in the tray." },
			{ icon: "palette", t: "Make it yours", d: "Catppuccin, Gruvbox, Dracula and Tokyo Night themes, in English and Brazilian Portuguese." },
		],
	},
	film: {
		eyebrow: "Watch",
		title: "One photo, every device you own.",
		main: "WingDrive in 42 seconds",
		clips: {
			wingdrop: "Send photos both ways with Wingdrop",
			themes: "Make your own theme",
			vertical: "Receive it, reach it, find it",
		},
	},
	showcase: {
		eyebrow: "A closer look",
		title: "Fast to read. Calm to use.",
		tabs: [
			{ id: "grid", t: "Grid + Inspector", img: "WingGridView", alt: "Grid view with the Inspector panel open, dark theme" },
			{ id: "list", t: "List + Git", img: "WingListView", alt: "List view of a project with expanded folders and Git emblems" },
			{ id: "search", t: "Search", img: "WingSearch", alt: "Search with kind, extension, size and date filters" },
			{ id: "media", t: "Media", img: "WingMediaView", alt: "Media view of a photo folder" },
			{ id: "columns", t: "Columns", img: "WingColumnView", alt: "Column view of nested folders" },
			{ id: "size", t: "Size map", img: "WingSizeView", alt: "Size view showing which folders use the most space" },
		],
	},
	why: {
		eyebrow: "Why WingDrive",
		title: "Different by design.",
		lead: "Most tools either lock your files into a cloud or forget everything the moment a drive is unplugged. WingDrive does neither.",
		items: [
			{ img: "privacy", t: "Local-first. Yours.", d: "Indexing, thumbnails and search run on your machine. No account, no telemetry, no central server. Back up the whole library by copying one folder." },
			{ img: "identity", t: "It knows what a file is", d: "Every file gets a BLAKE3 content identity, so the same photo on your laptop and on Google Drive is recognized as one file. Large files need only 58 KB sampled." },
			{ img: "devices", t: "Your devices, paired directly", d: "Pair laptop, phone and home server with a 12-word code or a QR. Traffic is end-to-end encrypted over Iroh/QUIC, with no server of ours in the middle." },
			{ img: "cloud", t: "Clouds as plain volumes", d: "Google Drive and Google Photos sign in through your browser, with several accounts per library. S3, Dropbox, OneDrive, Azure Blob and GCS mount as volumes too. Copy, move, edit and sync them like local folders; credentials stay encrypted with your library key." },
		],
	},
	sync: {
		eyebrow: "Devices",
		title: "Pair once. Your library follows you.",
		lead: "Library sync shares the index, tags and metadata between the devices you own. Wingdrop sends files to a paired device in one click.",
		steps: [
			{ t: "Generate a code", d: "One device shows 12 words or a QR code, valid for five minutes and never reused." },
			{ t: "Join from the other", d: "Ed25519 signatures and a challenge prove both sides. Local network or across the internet with relay fallback." },
			{ t: "Sync and send", d: "The library stays in step, and renamed or reinstalled devices keep their names current." },
		],
	},
	cloud: {
		eyebrow: "Cloud",
		title: "Every cloud, one address space.",
		lead: "Cloud paths use the URIs you already know, like s3://, gdrive:// and onedrive://. Copy a path from WingDrive and paste it into the provider's own CLI.",
	},
	adaptersHome: {
		eyebrow: "Adapters",
		title: "Your notes and code, next to your files.",
		lead: "Adapters bring other apps into your library: Obsidian vaults with their tags and links, GitHub repositories, stars, issues and pull requests. Install them from the store inside WingDrive; each sync reads only what changed.",
		points: [
			{ t: "Signed store", d: "Every adapter is reviewed before it is published, and WingDrive checks the registry's signature and each download before installing." },
			{ t: "You see the access first", d: "The files, hosts and secrets an adapter needs are listed before you install, and again when an update asks for more." },
			{ t: "Isolated on Linux", d: "Adapters run in a sandbox that holds only what they declare, with no network unless they need it." },
		],
		browse: "Browse adapters",
		guide: "Read the guide",
		alt: "Obsidian's details in WingDrive's adapter store: what it reads, no network, and a note that the access is enforced on this computer",
	},
	arch: {
		eyebrow: "Under the hood",
		title: "One daemon. Many thin clients.",
		lead: "A single wing-daemon owns all state. The desktop app, the wing CLI and wing-server with its web interface speak JSON-RPC to it, so a script and a window always see the same library.",
		clients: ["Desktop app", "wing CLI", "Web · wing-server", "Mobile (embedded core)"],
		core: "wing-daemon",
		layers: ["Actions & queries (CQRS)", "Jobs that resume", "Indexer + watcher", "P2P networking", "SQLite library"],
		storage: ["Local disks", "Removable drives", "Cloud volumes", "Paired devices"],
	},
	platforms: {
		eyebrow: "Platforms",
		title: "Where WingDrive runs today",
		items: [
			{ os: "Linux", s: "Supported", tone: "ok", d: "AppImage, .deb, Flatpak and AUR (wingdrive-bin, wingdrive-nightly)." },
			{ os: "Windows 10 / 11", s: "Supported", tone: "ok", d: ".exe and .msi installers with signed updates. SmartScreen may warn on builds without Authenticode." },
			{ os: "macOS", s: "Preview", tone: "warn", d: ".dmg for Apple silicon and Intel, signed ad hoc. Notarization and auto-updates are planned for milestone M3." },
			{ os: "Server", s: "Supported", tone: "ok", d: "Docker image for x86_64 and ARM64, or the wing-server archive for Linux x86_64." },
			{ os: "Android", s: "Supported", tone: "ok", d: "ARM64 APK: browse, copy, move and sync your files on Android." },
		],
	},
	roadmap: {
		eyebrow: "Roadmap",
		title: "Where we are, where we're going",
		items: [
			{ m: "M1–2", s: "Done", t: "Linux desktop integration and a dual-pane Explorer." },
			{ m: "M3 + M5", s: "Now", t: "Reliable installs and upgrades. Measure indexing costs and explain search options." },
			{ m: "M4", s: "Next", t: "Find files from an offline device and recover a verified copy when it reconnects." },
			{ m: "M6–7", s: "Next", t: "Protect the last copy, restore libraries and revoke shared access." },
			{ m: "M8–9", s: "Later", t: "Expand storage providers, imports, extensions and local assistance with explicit permissions." },
		],
	},
	cta: {
		title: "Give your drives wings.",
		lead: "Free and open source. Install it in a minute, keep every file exactly where it is.",
		primary: "Download WingDrive",
		secondary: "Star on GitHub",
	},
	footer: {
		tagline: "Every drive you own, in one fast file manager. Local-first. Indexed. Yours.",
		product: "Product",
		resources: "Resources",
		community: "Community",
		links: {
			features: "Features",
			download: "Download",
			adapters: "Adapters",
			changelog: "Changelog",
			roadmap: "Roadmap",
			docs: "Documentation",
			install: "Installation",
			selfhost: "Self-hosting",
			cli: "CLI",
			github: "Source code",
			issues: "Report a bug",
			discussions: "Discussions",
			discord: "Discord",
			sponsor: "Sponsor",
			about: "About",
			privacy: "Privacy",
			terms: "Terms of Service",
			codeSigning: "Code signing policy",
		},
		legal: "WingDrive is open source under the Apache License 2.0.",
	},
	download: {
		title: "Download WingDrive",
		lead: "Free and open source, with SHA-256 checksums for every file. Pick your platform below.",
		latest: "Latest release",
		published: "Published",
		notes: "Release notes",
		all: "All releases",
		verify: "Verify your download",
		verifyLead: "Every release ships SHA256SUMS files. Check the file before you run it:",
		codeSigning: "How Windows releases are signed: code signing policy",
		recommended: "Recommended for you",
		linux: {
			t: "Linux",
			s: "Supported",
			d: "x86_64. The AppImage runs on any distribution; the .deb fits Debian, Ubuntu and derivatives; the Flatpak installs on any distribution with Flatpak.",
			aurT: "Arch Linux and derivatives",
			aurD: "wingdrive-bin follows stable releases. wingdrive-nightly follows every release, alpha, beta and rc included.",
		},
		windows: {
			t: "Windows 10 and 11",
			s: "Supported",
			d: "x64. The installers are not signed yet, so SmartScreen warns on first run: choose “More info”, then “Run anyway”.",
		},
		mac: {
			t: "macOS",
			s: "From source",
			d: "Prebuilt, signed builds are planned for milestone M3. Until then, build from source:",
			preview: "Preview",
			dmg: "Signed ad hoc, not yet notarized: after moving WingDrive to Applications, clear the download quarantine once.",
		},
		android: {
			t: "Android",
			s: "Supported",
			d: "Install the ARM64 APK to browse and manage files on Android.",
		},
		server: {
			t: "Headless server",
			s: "Supported",
			d: "Run the daemon and the web interface on a NAS, a home server or a VPS. Set WING_AUTH before exposing it.",
			archivesT: "Without Docker",
			archivesD: "wing-server and the wing command line with their media libraries, for Linux x86_64 (glibc 2.39 or newer). The Windows archive holds wing.exe and wing-daemon.exe.",
			cliWindows: "Windows CLI .zip",
		},
		source: {
			t: "Build from source",
			d: "Needs the Rust toolchain pinned in rust-toolchain.toml, Bun 1.4.3+ and just.",
		},
		after: "After installing, WingDrive can open folders for xdg-open and “Show in folder” in other apps, start with your session and stay in the tray.",
	},
	about: {
		title: "About WingDrive",
		lead: "A file manager that treats every drive you own as one library, and treats you as the owner of your data.",
		storyT: "The story",
		story: [
			"Our files are scattered: a laptop SSD, an external disk in a drawer, a phone, a couple of cloud accounts. Each place has its own app, its own search and its own idea of what a file is.",
			"WingDrive puts a fast index on top of all of them. Files never move unless you move them. The index lives on your machine, recognizes the same file wherever it is, and travels only between devices you paired yourself.",
			"The first goal is humble and concrete: to be a file manager good enough to be your default on Linux. Everything else, from device sync to semantic search, is built on that foundation.",
		],
		principlesT: "Principles",
		principles: [
			{ t: "You are sovereign", d: "Local-first by default. No account, no telemetry, no lock-in. Your files stay in their original locations." },
			{ t: "Content is king", d: "WingDrive understands what a file is, not only where it is, so duplicates and copies across devices make sense." },
			{ t: "Never lose data", d: "Destructive operations are guarded, copies are atomic, and undo exists for the moves you regret." },
			{ t: "Open by default", d: "Apache-2.0, built in the open, with the roadmap and every sprint published in the repository." },
		],
		makerT: "Who builds it",
		maker: "WingDrive is built in the open by Bernardo Gomes, its author and maintainer. Bug reports, ideas and pull requests are welcome, and sponsorships keep the project moving.",
		creditsT: "Credits",
		credits: "WingDrive is an independent project derived from open-source code whose original authors are credited in CREDITS.md. It builds on great open-source work such as Tauri, Iroh, OpenDAL, SQLite and BLAKE3.",
		contact: "Contact",
	},
	changelog: {
		title: "Changelog",
		lead: "Every notable change, release by release. Generated from CHANGELOG.md in the repository.",
	},
	privacy: {
		title: "Privacy Policy",
		lead: "Short version: WingDrive collects nothing. Your files and accounts stay on your devices.",
		updated: "Last updated: December 8, 2026",
		sections: [
			{
				h: "The app",
				p: [
					"The WingDrive app has no telemetry, no analytics and no WingDrive account. Indexing, thumbnails and search run on your device. Data travels only between devices you pair, end-to-end encrypted, or to cloud services you connect yourself.",
					"WingDrive has no servers that receive your files, your metadata or your account data. The maintainer cannot see anything you do in the app.",
				],
			},
			{
				h: "Google accounts",
				p: [
					"When you connect a Google account in Settings > Integrations, your browser shows Google's consent page and WingDrive asks only for the access you choose: your basic profile (name, email address and picture) to name the account; Google Drive, limited to the files WingDrive created and the files and folders you pick in Google's file picker, to browse, download, upload, rename, move and delete them (with your own Google Cloud client, all of your Drive); and Google Photos, to upload the photos and videos you choose, list and fill the albums WingDrive created, and import the items you pick in Google's photo picker. WingDrive cannot see the rest of your Photos library.",
					"WingDrive uses this data only to show your Drive and Photos inside the app and to run the actions you start, such as copying files, syncing folders or uploading photos. It does not use Google data for advertising, does not sell it, does not transfer it to anyone, and does not use it to train AI or machine-learning models. No person reads it. Data leaves your device only when you move it yourself, for example by copying a Drive file to another of your paired devices.",
					"WingDrive talks to Google directly from your device over HTTPS (TLS). The OAuth refresh token and the account profile are stored only on your device, encrypted with your library's key. While you browse, names, sizes and dates of Drive items are kept in memory; cloud sync keeps the names and revisions of the files it syncs in your library. Files you preview or open from Drive are copied to a cache folder on your device, removed after 7 days. Files you download or import are saved where you choose and stay yours. Nothing is sent to a WingDrive server, because there is none.",
					"WingDrive's use and transfer to any other app of information received from Google APIs will adhere to the Google API Services User Data Policy, including the Limited Use requirements.",
				],
			},
			{
				h: "Microsoft accounts",
				p: [
					"When you connect a Microsoft account, WingDrive asks for your basic profile and read and write access to your OneDrive. The same rules apply: the data is used only for the actions you start in the app, the refresh token is stored encrypted on your device, and nothing is shared, sold or sent to WingDrive.",
				],
			},
			{
				h: "The Android app",
				p: [
					"On Android, WingDrive asks for these permissions, and uses each only for the feature named: All files access, to list, copy, move, rename, trash and index the folders you choose; the camera, only to scan a pairing QR code, with no photo or video saved; local network and Wi-Fi multicast, to find and reach your paired devices; and notifications, a foreground service and battery optimization exemption, only when you turn on Settings > Background so syncing goes on with the screen off.",
					"None of these permissions sends data to WingDrive. Files and metadata move only between your paired devices, encrypted in transit, or to the cloud accounts you connect. You can revoke any permission in Android settings.",
				],
			},
			{
				h: "Removing access",
				p: [
					"Disconnect an account in Settings > Integrations to delete its tokens from your device; for Google, WingDrive also revokes the grant. You can always remove WingDrive at myaccount.google.com/permissions or account.live.com/consent/Manage. Deleting the library folder deletes everything WingDrive stored.",
				],
			},
			{
				h: "This website",
				p: [
					"This website has no cookies, no analytics and no third-party trackers. The download page asks the public GitHub API for the latest release from your browser, which GitHub may log like any request.",
				],
			},
			{
				h: "Connections the app makes on its own",
				p: [
					"WingDrive sends no information about you or your files to anyone. A few features reach the network without you starting an action each time; each one can be turned off:",
					"Updates: the desktop app downloads the release manifest (latest.json) from GitHub shortly after it starts, to tell you when a new version exists. Turn it off in Settings > General > Updates > Check for updates automatically.",
					"Adapter updates: the daemon downloads the signed adapter index from the GitHub releases of github.com/bernardopg/wingdrive-adapters shortly after it starts and every six hours. Turn it off in Settings > General > Adapter updates > Check adapters for updates.",
					"Device pairing and sync: so that your paired devices can find each other, the daemon publishes its device key and network addresses to the iroh discovery service (dns.iroh.link) and may route encrypted traffic through iroh relay servers run by n0, the makers of iroh. The relays cannot read that traffic, which is end-to-end encrypted. Turn it off in Settings > Services > Networking.",
					"GitHub, wingdrive.org and n0 may log these requests like any other, under their own privacy policies.",
				],
			},
			{
				h: "Contact",
				p: ["Questions or requests about privacy: bernardo.gomes@bebitterbebetter.com.br."],
			},
		],
	},
	codeSigning: {
		title: "Code signing policy",
		lead: "How WingDrive's Windows releases are signed, who can sign them, and what the signed programs do on your computer.",
		updated: "Last updated: December 8, 2026",
		sections: [
			{
				h: "Signing",
				p: [
					"Free code signing provided by SignPath.io, certificate by SignPath Foundation.",
					"Only programs built from the source code in github.com/bernardopg/wingdrive by its GitHub Actions workflows are signed: the WingDrive app, the wing-daemon and wing programs, and the Windows installers. Each release is built on GitHub's runners from a tagged commit, and every signing request is approved by hand before SignPath signs it. Releases published before this program started are not signed.",
				],
			},
			{
				h: "Team roles",
				p: [
					"Committers and reviewers: Bernardo Gomes (github.com/bernardopg), the author and maintainer. Changes from other contributors arrive as pull requests and are reviewed before they are merged.",
					"Approvers: Bernardo Gomes (github.com/bernardopg) approves each signing request.",
					"Every team member uses multi-factor authentication on GitHub and SignPath.",
				],
			},
			{
				h: "Privacy policy",
				p: [
					"This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it. The automatic update and adapter checks and device discovery it can do on its own, and the settings that turn each one off, are listed in the privacy policy at wingdrive.org/privacy/.",
				],
			},
			{
				h: "Reporting",
				p: [
					"Report a signed program that misbehaves, or a signature you do not trust, to bernardo.gomes@bebitterbebetter.com.br or privately through GitHub Security Advisories.",
				],
			},
		],
	},
	terms: {
		title: "Terms of Service",
		lead: "WingDrive is free, open-source software. These terms cover the app, its cloud integrations and this website.",
		updated: "Last updated: November 13, 2026",
		sections: [
			{
				h: "License",
				p: [
					"WingDrive is distributed under the Apache License 2.0. You may use, copy, modify and distribute it under that license. The license text in the repository prevails over anything on this page.",
				],
			},
			{
				h: "Your data and your accounts",
				p: [
					"Your files stay yours. WingDrive runs on your devices and acts only on your instructions. When you connect a cloud account such as Google Drive, Google Photos or OneDrive, you authorize WingDrive to act on that account on your behalf, and you remain bound by that provider's own terms.",
					"You can disconnect any account at any time in Settings > Integrations. How WingDrive handles account data is described in the Privacy Policy.",
				],
			},
			{
				h: "Acceptable use",
				p: [
					"Do not use WingDrive to access accounts or files you are not allowed to access, to break the law, or to break the terms of the cloud services you connect.",
				],
			},
			{
				h: "No warranty",
				p: [
					"WingDrive is provided \"as is\", without warranties of any kind. File operations such as moving, syncing and deleting can lose data if something goes wrong. Keep backups of anything important. To the extent the law allows, the authors are not liable for any damage or data loss that results from using WingDrive.",
				],
			},
			{
				h: "Changes",
				p: [
					"These terms may change as WingDrive evolves. The date at the top shows the latest version, and the history is public in the repository.",
				],
			},
			{
				h: "Contact",
				p: ["bernardo.gomes@bebitterbebetter.com.br"],
			},
		],
	},
	docs: {
		title: "Documentation",
		lead: "Install WingDrive, learn the concepts and get the most out of it.",
		onThisPage: "On this page",
		edit: "Full technical docs on GitHub",
		editPage: "Edit this page",
		quickTitle: "Start in three steps",
		quick: [
			{ slug: "installation", t: "Install", d: "AUR, AppImage, .deb, Windows installer, Android APK or Docker." },
			{ slug: "first-run", t: "Add your folders", d: "Create a library and pick the folders WingDrive indexes." },
			{ slug: "explorer", t: "Find your way", d: "Views, search, Quick Preview, tabs and shortcuts." },
		],
		newTitle: "New in {v}",
		newText: "The library search finds notes, issues and sessions from your sources next to files, and Android keeps syncing in the background.",
		newLink: "Searching your sources",
		newHref: "/docs/adapters/#search-your-sources",
		prev: "Previous",
		next: "Next",
		search: "Filter pages…",
	},
	notFound: {
		title: "This page flew away.",
		lead: "The address may have changed. Try the home page or the documentation.",
		home: "Go home",
	},
};

export type Strings = typeof en;

const pt: Strings = {
	benchmarks: "Como medimos a indexação, a busca e a cópia de arquivos",
	meta: {
		title: "WingDrive — Todos os seus drives em um gerenciador de arquivos rápido",
		description:
			"WingDrive é um gerenciador de arquivos local-first e de código aberto que indexa suas pastas, drives externos e volumes na nuvem em uma biblioteca rápida. Sem conta, sem telemetria.",
	},
	nav: {
		blog: "Blog",
		features: "Recursos",
		why: "Por que WingDrive",
		docs: "Docs",
		adapters: "Adaptadores",
		download: "Download",
		about: "Sobre",
		changelog: "Novidades",
		github: "GitHub",
		skip: "Pular para o conteúdo",
		menu: "Menu",
		lang: "English",
	},
	hero: {
		badge: "{v} saiu · Atualizações assinadas",
		title1: "Todos os seus drives,",
		title2: "em um gerenciador de arquivos rápido.",
		lead: "O WingDrive indexa suas pastas, drives externos e volumes na nuvem em uma só biblioteca. Os arquivos ficam onde estão; o índice deixa tudo rápido de navegar, buscar e reconhecer entre os seus dispositivos.",
		ctaDownload: "Baixar para",
		ctaDocs: "Ler a documentação",
		meta: ["Código aberto · Apache-2.0", "Sem conta", "Sem telemetria"],
	},
	strip: {
		title: "Feito sobre uma base moderna e auditável",
		items: ["Rust", "Tokio", "SQLite", "Iroh / QUIC", "BLAKE3", "OpenDAL", "Tauri 2", "React 19"],
	},
	universe: {
		eyebrow: "Uma biblioteca",
		title: "Seu SSD, seu HD, seu pendrive e suas nuvens, em uma só visão.",
		lead: "Adicione uma pasta, conecte um drive ou ligue um bucket. O WingDrive indexa tudo no mesmo sistema de arquivos virtual, então busca, tags e prévias funcionam igual em todo lugar. Arraste para girar a cena.",
		labels: { ssd: "SSD interno", hdd: "HD externo", usb: "Pendrive", nas: "Servidor doméstico", cloud: "Volumes na nuvem" },
		stats: [
			{ k: "40+", v: "serviços de nuvem via OpenDAL" },
			{ k: "58 KB", v: "lidos para identificar um arquivo de 10 GB" },
			{ k: "0", v: "bytes de telemetria" },
		],
	},
	features: {
		eyebrow: "Recursos",
		title: "Tudo o que um gerenciador de arquivos deve fazer. E mais.",
		lead: "O WingDrive quer substituir o Dolphin, o Nautilus ou o Yazi como gerenciador de arquivos padrão no Linux, e já aguenta um dia inteiro de trabalho.",
		items: [
			{ icon: "search", t: "Encontre em segundos", d: "A busca refina por tipo, extensão, tamanho, data e arquivos ocultos, com contagens sobre o resultado inteiro, não só a primeira página." },
			{ icon: "views", t: "Veja pastas do seu jeito", d: "Visões em grade, lista, colunas, mídia e tamanho, seções por tipo ou data, e Quick Preview para imagens, vídeo, áudio, PDF, texto e código." },
			{ icon: "terminal", t: "Trabalhe onde o código está", d: "Emblemas do Git em arquivos e pastas, pastas expansíveis na lista, Explorer em dois painéis (F3) e um terminal acoplado à visão (F4)." },
			{ icon: "undo", t: "Desfazer de verdade", d: "Copiar, sobrescrever, mover e enviar à lixeira ficam registrados. Ctrl+Z reverte, e o que mudou desde então fica intocado." },
			{ icon: "box", t: "A caixa de ferramentas completa", d: "Copiar Para e Mover Para, compactar e extrair, modelos, service menus do Dolphin, permissões e checksums SHA-256." },
			{ icon: "shield", t: "Operações protegidas", d: "Cópias checam espaço e conflitos antes e nunca escrevem dentro da própria origem. A exclusão segura recusa sistemas de arquivos copy-on-write." },
			{ icon: "linux", t: "Nativo no Linux", d: "Abre pastas para o xdg-open e o “Mostrar na pasta”, inicia com a sessão e fica na bandeja." },
			{ icon: "palette", t: "Do seu jeito", d: "Temas Catppuccin, Gruvbox, Dracula e Tokyo Night, em inglês e português do Brasil." },
		],
	},
	film: {
		eyebrow: "Assista",
		title: "Uma foto, todos os seus dispositivos.",
		main: "O WingDrive em 42 segundos",
		clips: {
			wingdrop: "Envie fotos nos dois sentidos com o Wingdrop",
			themes: "Crie seu próprio tema",
			vertical: "Receba, acesse, encontre",
		},
	},
	showcase: {
		eyebrow: "De perto",
		title: "Rápido de ler. Calmo de usar.",
		tabs: [
			{ id: "grid", t: "Grade + Inspector", img: "WingGridView", alt: "Visão em grade com o painel Inspector aberto, tema escuro" },
			{ id: "list", t: "Lista + Git", img: "WingListView", alt: "Lista de um projeto com pastas expandidas e emblemas do Git" },
			{ id: "search", t: "Busca", img: "WingSearch", alt: "Busca com filtros de tipo, extensão, tamanho e data" },
			{ id: "media", t: "Mídia", img: "WingMediaView", alt: "Visão de mídia de uma pasta de fotos" },
			{ id: "columns", t: "Colunas", img: "WingColumnView", alt: "Visão em colunas de pastas aninhadas" },
			{ id: "size", t: "Mapa de tamanho", img: "WingSizeView", alt: "Visão de tamanho mostrando as pastas que mais ocupam espaço" },
		],
	},
	why: {
		eyebrow: "Por que WingDrive",
		title: "Diferente por projeto.",
		lead: "A maioria das ferramentas prende seus arquivos numa nuvem ou esquece tudo no momento em que um drive é desconectado. O WingDrive não faz nenhum dos dois.",
		items: [
			{ img: "privacy", t: "Local-first. Seu.", d: "Indexação, miniaturas e busca rodam na sua máquina. Sem conta, sem telemetria, sem servidor central. Faça backup da biblioteca inteira copiando uma pasta." },
			{ img: "identity", t: "Ele sabe o que um arquivo é", d: "Cada arquivo ganha uma identidade de conteúdo BLAKE3, então a mesma foto no notebook e no Google Drive é reconhecida como um só arquivo. Arquivos grandes precisam de só 58 KB amostrados." },
			{ img: "devices", t: "Seus dispositivos, pareados direto", d: "Pareie notebook, celular e servidor doméstico com um código de 12 palavras ou um QR. O tráfego é criptografado ponta a ponta via Iroh/QUIC, sem servidor nosso no meio." },
			{ img: "cloud", t: "Nuvens como volumes comuns", d: "Google Drive e Google Fotos entram pelo navegador, com várias contas por biblioteca. S3, Dropbox, OneDrive, Azure Blob e GCS também montam como volumes. Copie, mova, edite e sincronize como pastas locais; as credenciais ficam criptografadas com a chave da biblioteca." },
		],
	},
	sync: {
		eyebrow: "Dispositivos",
		title: "Pareie uma vez. Sua biblioteca vai junto.",
		lead: "A sincronização da biblioteca compartilha o índice, as tags e os metadados entre os seus dispositivos. O Wingdrop envia arquivos a um dispositivo pareado com um clique.",
		steps: [
			{ t: "Gere um código", d: "Um dispositivo mostra 12 palavras ou um QR code, válido por cinco minutos e nunca reutilizado." },
			{ t: "Entre pelo outro", d: "Assinaturas Ed25519 e um desafio provam os dois lados. Na rede local ou pela internet, com relay de reserva." },
			{ t: "Sincronize e envie", d: "A biblioteca fica em dia, e dispositivos renomeados ou reinstalados mantêm o nome atualizado." },
		],
	},
	cloud: {
		eyebrow: "Nuvem",
		title: "Todas as nuvens, um só espaço de endereços.",
		lead: "Caminhos na nuvem usam as URIs que você já conhece, como s3://, gdrive:// e onedrive://. Copie um caminho no WingDrive e cole na CLI do próprio provedor.",
	},
	adaptersHome: {
		eyebrow: "Adaptadores",
		title: "Suas notas e seu código, junto com seus arquivos.",
		lead: "Adaptadores trazem outros apps para a sua biblioteca: cofres do Obsidian com tags e links, repositórios, estrelas, issues e pull requests do GitHub. Instale pela loja dentro do WingDrive; cada sincronização lê só o que mudou.",
		points: [
			{ t: "Loja assinada", d: "Todo adaptador é revisado antes de ser publicado, e o WingDrive confere a assinatura do registro e cada download antes de instalar." },
			{ t: "Você vê o acesso antes", d: "Os arquivos, servidores e segredos de que o adaptador precisa aparecem antes de instalar, e de novo quando uma atualização pede mais." },
			{ t: "Isolado no Linux", d: "Os adaptadores rodam num sandbox que só contém o que eles declaram, sem rede a não ser que precisem." },
		],
		browse: "Ver adaptadores",
		guide: "Ler o guia",
		alt: "Detalhes do Obsidian na loja de adaptadores do WingDrive: o que ele lê, sem rede, e o aviso de que o acesso é aplicado neste computador",
	},
	arch: {
		eyebrow: "Por dentro",
		title: "Um daemon. Vários clientes leves.",
		lead: "Um único wing-daemon guarda todo o estado. O app desktop, a CLI wing e o wing-server com sua interface web falam JSON-RPC com ele, então um script e uma janela sempre veem a mesma biblioteca.",
		clients: ["App desktop", "CLI wing", "Web · wing-server", "Mobile (core embutido)"],
		core: "wing-daemon",
		layers: ["Ações e consultas (CQRS)", "Jobs que retomam", "Indexador + watcher", "Rede P2P", "Biblioteca SQLite"],
		storage: ["Discos locais", "Drives removíveis", "Volumes na nuvem", "Dispositivos pareados"],
	},
	platforms: {
		eyebrow: "Plataformas",
		title: "Onde o WingDrive roda hoje",
		items: [
			{ os: "Linux", s: "Suportado", tone: "ok", d: "AppImage, .deb, Flatpak e AUR (wingdrive-bin, wingdrive-nightly)." },
			{ os: "Windows 10 / 11", s: "Suportado", tone: "ok", d: "Instaladores .exe e .msi com atualização assinada. O SmartScreen pode avisar em versões sem Authenticode." },
			{ os: "macOS", s: "Prévia", tone: "warn", d: ".dmg para Apple silicon e Intel, com assinatura ad hoc. Notarização e atualização automática estão planejadas para o marco M3." },
			{ os: "Servidor", s: "Suportado", tone: "ok", d: "Imagem Docker para x86_64 e ARM64, ou o arquivo wing-server para Linux x86_64." },
			{ os: "Android", s: "Suportado", tone: "ok", d: "APK ARM64: navegue, copie, mova e sincronize seus arquivos no Android." },
		],
	},
	roadmap: {
		eyebrow: "Roadmap",
		title: "Onde estamos, para onde vamos",
		items: [
			{ m: "M1–2", s: "Feito", t: "Integração ao desktop Linux e Explorer com dois painéis." },
			{ m: "M3 + M5", s: "Agora", t: "Instalação e atualização confiáveis. Medir o custo da indexação e explicar as opções de busca." },
			{ m: "M4", s: "A seguir", t: "Encontrar arquivos de um aparelho offline e recuperar uma cópia verificada ao reconectar." },
			{ m: "M6–7", s: "A seguir", t: "Proteger a última cópia, restaurar bibliotecas e revogar acessos compartilhados." },
			{ m: "M8–9", s: "Depois", t: "Ampliar provedores, importações, extensões e assistência local com permissões explícitas." },
		],
	},
	cta: {
		title: "Dê asas aos seus drives.",
		lead: "Livre e de código aberto. Instale em um minuto e mantenha cada arquivo exatamente onde está.",
		primary: "Baixar o WingDrive",
		secondary: "Estrela no GitHub",
	},
	footer: {
		tagline: "Todos os seus drives em um gerenciador de arquivos rápido. Local-first. Indexado. Seu.",
		product: "Produto",
		resources: "Recursos",
		community: "Comunidade",
		links: {
			features: "Recursos",
			download: "Download",
			adapters: "Adaptadores",
			changelog: "Novidades",
			roadmap: "Roadmap",
			docs: "Documentação",
			install: "Instalação",
			selfhost: "Auto-hospedagem",
			cli: "CLI",
			github: "Código-fonte",
			issues: "Relatar um bug",
			discussions: "Discussões",
			discord: "Discord",
			sponsor: "Apoiar",
			about: "Sobre",
			privacy: "Privacidade",
			terms: "Termos de Serviço",
			codeSigning: "Política de assinatura de código",
		},
		legal: "O WingDrive é código aberto sob a Licença Apache 2.0.",
	},
	download: {
		title: "Baixar o WingDrive",
		lead: "Livre e de código aberto, com checksums SHA-256 para cada arquivo. Escolha sua plataforma abaixo.",
		latest: "Última versão",
		published: "Publicada em",
		notes: "Notas da versão",
		all: "Todas as versões",
		verify: "Verifique o download",
		verifyLead: "Toda release traz arquivos SHA256SUMS. Confira o arquivo antes de executar:",
		codeSigning: "Como as releases do Windows são assinadas: política de assinatura de código (code signing policy)",
		recommended: "Recomendado para você",
		linux: {
			t: "Linux",
			s: "Suportado",
			d: "x86_64. O AppImage roda em qualquer distribuição; o .deb serve para Debian, Ubuntu e derivados; o Flatpak instala em qualquer distribuição com Flatpak.",
			aurT: "Arch Linux e derivados",
			aurD: "wingdrive-bin acompanha as versões estáveis. wingdrive-nightly acompanha todas, incluindo alpha, beta e rc.",
		},
		windows: {
			t: "Windows 10 e 11",
			s: "Suportado",
			d: "x64. Os instaladores ainda não são assinados, então o SmartScreen avisa na primeira execução: escolha “Mais informações” e depois “Executar assim mesmo”.",
		},
		mac: {
			t: "macOS",
			s: "Pelo código-fonte",
			d: "Builds prontos e assinados estão planejados para o marco M3. Até lá, compile pelo código-fonte:",
			preview: "Prévia",
			dmg: "Assinado ad hoc, ainda sem notarização: depois de mover o WingDrive para Aplicativos, limpe a quarentena do download uma vez.",
		},
		android: {
			t: "Android",
			s: "Suportado",
			d: "Instale o APK ARM64 para navegar e gerenciar arquivos no Android.",
		},
		server: {
			t: "Servidor headless",
			s: "Suportado",
			d: "Rode o daemon e a interface web num NAS, servidor doméstico ou VPS. Defina WING_AUTH antes de expor.",
			archivesT: "Sem Docker",
			archivesD: "wing-server e a linha de comando wing com as bibliotecas de mídia, para Linux x86_64 (glibc 2.39 ou mais nova). O arquivo do Windows traz wing.exe e wing-daemon.exe.",
			cliWindows: "CLI do Windows .zip",
		},
		source: {
			t: "Compilar pelo código-fonte",
			d: "Precisa do toolchain Rust fixado em rust-toolchain.toml, Bun 1.4.3+ e just.",
		},
		after: "Depois de instalar, o WingDrive pode abrir pastas para o xdg-open e o “Mostrar na pasta” de outros apps, iniciar com a sessão e ficar na bandeja.",
	},
	about: {
		title: "Sobre o WingDrive",
		lead: "Um gerenciador de arquivos que trata todos os seus drives como uma só biblioteca, e trata você como dono dos seus dados.",
		storyT: "A história",
		story: [
			"Nossos arquivos vivem espalhados: o SSD do notebook, um HD externo na gaveta, o celular, algumas contas de nuvem. Cada lugar tem seu app, sua busca e sua ideia do que é um arquivo.",
			"O WingDrive coloca um índice rápido por cima de todos eles. Os arquivos não saem do lugar a menos que você os mova. O índice vive na sua máquina, reconhece o mesmo arquivo onde quer que ele esteja e só viaja entre dispositivos que você mesmo pareou.",
			"O primeiro objetivo é modesto e concreto: ser um gerenciador de arquivos bom o bastante para ser o seu padrão no Linux. Todo o resto, da sincronização entre dispositivos à busca semântica, é construído sobre essa base.",
		],
		principlesT: "Princípios",
		principles: [
			{ t: "Você é soberano", d: "Local-first por padrão. Sem conta, sem telemetria, sem aprisionamento. Seus arquivos ficam nos lugares originais." },
			{ t: "O conteúdo manda", d: "O WingDrive entende o que um arquivo é, não só onde ele está, então duplicatas e cópias entre dispositivos fazem sentido." },
			{ t: "Nunca perder dados", d: "Operações destrutivas são protegidas, cópias são atômicas e existe desfazer para os movimentos que você se arrepende." },
			{ t: "Aberto por padrão", d: "Apache-2.0, feito às claras, com o roadmap e cada sprint publicados no repositório." },
		],
		makerT: "Quem faz",
		maker: "O WingDrive é feito às claras por Bernardo Gomes, autor e mantenedor. Relatos de bugs, ideias e pull requests são bem-vindos, e o patrocínio mantém o projeto andando.",
		creditsT: "Créditos",
		credits: "O WingDrive é um projeto independente derivado de código aberto cujos autores originais estão creditados em CREDITS.md. Ele se apoia em ótimos projetos abertos como Tauri, Iroh, OpenDAL, SQLite e BLAKE3.",
		contact: "Contato",
	},
	changelog: {
		title: "Novidades",
		lead: "Cada mudança relevante, versão a versão. Gerado a partir do CHANGELOG.md do repositório (em inglês).",
	},
	privacy: {
		title: "Política de Privacidade",
		lead: "Versão curta: o WingDrive não coleta nada. Seus arquivos e contas ficam nos seus dispositivos.",
		updated: "Última atualização: 28 de novembro de 2026",
		sections: [
			{
				h: "O app",
				p: [
					"O app WingDrive não tem telemetria, analytics nem conta WingDrive. Indexação, miniaturas e busca rodam no seu dispositivo. Os dados só viajam entre dispositivos que você pareia, com criptografia ponta a ponta, ou para serviços de nuvem que você mesmo conecta.",
					"O WingDrive não tem servidores que recebam seus arquivos, seus metadados ou os dados das suas contas. O mantenedor não vê nada do que você faz no app.",
				],
			},
			{
				h: "Contas Google",
				p: [
					"Quando você conecta uma conta Google em Configurações > Integrações, o navegador mostra a página de consentimento do Google e o WingDrive pede só o acesso que você escolher: seu perfil básico (nome, e-mail e foto) para identificar a conta; o Google Drive, limitado aos arquivos que o WingDrive criou e aos arquivos e pastas que você escolher no seletor de arquivos do Google, para navegar, baixar, enviar, renomear, mover e excluir esses itens (com seu próprio cliente do Google Cloud, todo o seu Drive); e o Google Fotos, para enviar as fotos e vídeos que você escolher, listar e preencher os álbuns criados pelo WingDrive e importar os itens que você escolher no seletor de fotos do Google. O WingDrive não vê o restante da sua biblioteca do Fotos.",
					"O WingDrive usa esses dados só para mostrar seu Drive e seu Fotos dentro do app e para executar as ações que você inicia, como copiar arquivos, sincronizar pastas ou enviar fotos. Ele não usa dados do Google para publicidade, não os vende, não os transfere para ninguém e não os usa para treinar modelos de IA ou de aprendizado de máquina. Nenhuma pessoa os lê. Os dados só saem do seu dispositivo quando você mesmo os move, por exemplo ao copiar um arquivo do Drive para outro dispositivo seu pareado.",
					"O WingDrive fala com o Google direto do seu dispositivo, por HTTPS (TLS). O token de atualização OAuth e o perfil da conta ficam só no seu dispositivo, criptografados com a chave da sua biblioteca. Enquanto você navega, nomes, tamanhos e datas dos itens do Drive ficam na memória; a sincronização com a nuvem guarda na sua biblioteca os nomes e revisões dos arquivos que sincroniza. Arquivos do Drive que você pré-visualiza ou abre são copiados para uma pasta de cache no seu dispositivo e removidos depois de 7 dias. Os arquivos que você baixa ou importa vão para onde você escolher e continuam seus. Nada é enviado a um servidor do WingDrive, porque ele não existe.",
					"O uso e a transferência, para qualquer outro app, de informações recebidas das APIs do Google pelo WingDrive seguem a Política de Dados do Usuário dos Serviços de API do Google, incluindo os requisitos de Uso Limitado.",
				],
			},
			{
				h: "Contas Microsoft",
				p: [
					"Quando você conecta uma conta Microsoft, o WingDrive pede seu perfil básico e acesso de leitura e escrita ao seu OneDrive. Valem as mesmas regras: os dados servem só para as ações que você inicia no app, o token de atualização fica criptografado no seu dispositivo e nada é compartilhado, vendido ou enviado ao WingDrive.",
				],
			},
			{
				h: "O app Android",
				p: [
					"No Android, o WingDrive pede estas permissões e usa cada uma só para o recurso indicado: acesso a todos os arquivos, para listar, copiar, mover, renomear, mandar para a lixeira e indexar as pastas que você escolher; a câmera, só para ler o QR code de pareamento, sem salvar foto ou vídeo; rede local e multicast de Wi-Fi, para encontrar e alcançar seus dispositivos pareados; e notificações, serviço em primeiro plano e isenção da otimização de bateria, só quando você ativa Configurações > Segundo plano para a sincronização continuar com a tela desligada.",
					"Nenhuma dessas permissões envia dados ao WingDrive. Arquivos e metadados só circulam entre os seus dispositivos pareados, com criptografia em trânsito, ou para as contas na nuvem que você conectar. Você pode revogar qualquer permissão nas configurações do Android.",
				],
			},
			{
				h: "Remover o acesso",
				p: [
					"Desconecte uma conta em Configurações > Integrações para apagar os tokens dela do seu dispositivo; no Google, o WingDrive também revoga a autorização. Você sempre pode remover o WingDrive em myaccount.google.com/permissions ou account.live.com/consent/Manage. Apagar a pasta da biblioteca apaga tudo o que o WingDrive guardou.",
				],
			},
			{
				h: "Este site",
				p: [
					"Este site não usa cookies, analytics nem rastreadores de terceiros. A página de download consulta a API pública do GitHub pelo seu navegador para saber a última versão, e o GitHub pode registrar essa requisição como qualquer outra.",
				],
			},
			{
				h: "Conexões que o app faz sozinho",
				p: [
					"O WingDrive não envia nenhuma informação sobre você ou seus arquivos para ninguém. Alguns recursos usam a rede sem que você inicie uma ação a cada vez; cada um pode ser desligado:",
					"Atualizações: o app desktop baixa o manifesto da versão (latest.json) do GitHub logo depois de abrir, para avisar quando existe uma versão nova. Desligue em Configurações > Geral > Atualizações > Verificar atualizações automaticamente.",
					"Atualizações de adaptadores: o daemon baixa o índice assinado de adaptadores das releases de github.com/bernardopg/wingdrive-adapters logo depois de iniciar e a cada seis horas. Desligue em Configurações > Geral > Atualizações de adaptadores > Procurar atualizações de adaptadores.",
					"Pareamento e sincronização: para que seus dispositivos pareados se encontrem, o daemon publica a chave e os endereços de rede do dispositivo no serviço de descoberta do iroh (dns.iroh.link) e pode passar tráfego criptografado pelos relays do iroh, mantidos pela n0, criadora do iroh. Os relays não leem esse tráfego, que é criptografado de ponta a ponta. Desligue em Configurações > Serviços > Rede.",
					"O GitHub, o wingdrive.org e a n0 podem registrar essas requisições como qualquer outra, conforme as políticas de privacidade deles.",
				],
			},
			{
				h: "Contato",
				p: ["Dúvidas ou pedidos sobre privacidade: bernardo.gomes@bebitterbebetter.com.br."],
			},
		],
	},
	codeSigning: {
		title: "Política de assinatura de código",
		lead: "Como as releases do WingDrive para Windows são assinadas, quem pode assiná-las e o que os programas assinados fazem no seu computador. Em inglês: code signing policy.",
		updated: "Última atualização: 8 de dezembro de 2026",
		sections: [
			{
				h: "Assinatura",
				p: [
					"Free code signing provided by SignPath.io, certificate by SignPath Foundation. (Assinatura de código gratuita fornecida pelo SignPath.io, certificado da SignPath Foundation.)",
					"Só são assinados os programas compilados a partir do código de github.com/bernardopg/wingdrive pelos workflows do GitHub Actions: o app WingDrive, os programas wing-daemon e wing e os instaladores do Windows. Cada release é compilada nos runners do GitHub a partir de um commit com tag, e cada pedido de assinatura é aprovado à mão antes de o SignPath assinar. As releases publicadas antes deste programa não são assinadas.",
				],
			},
			{
				h: "Papéis da equipe",
				p: [
					"Commit e revisão: Bernardo Gomes (github.com/bernardopg), autor e mantenedor. Mudanças de outras pessoas chegam como pull requests e são revisadas antes do merge.",
					"Aprovação: Bernardo Gomes (github.com/bernardopg) aprova cada pedido de assinatura.",
					"Todos na equipe usam autenticação em dois fatores no GitHub e no SignPath.",
				],
			},
			{
				h: "Política de privacidade",
				p: [
					"Este programa não transfere nenhuma informação para outros sistemas em rede, a não ser quando o usuário ou quem o instala ou opera pede isso. As verificações automáticas de atualização e de adaptadores e a descoberta de dispositivos que ele pode fazer sozinho, e as opções que desligam cada uma, estão na política de privacidade em wingdrive.org/pt/privacy/.",
				],
			},
			{
				h: "Denúncias",
				p: [
					"Relate um programa assinado com comportamento suspeito, ou uma assinatura em que você não confia, para bernardo.gomes@bebitterbebetter.com.br ou em particular pelo GitHub Security Advisories.",
				],
			},
		],
	},
	terms: {
		title: "Termos de Serviço",
		lead: "O WingDrive é software livre e de código aberto. Estes termos cobrem o app, as integrações com a nuvem e este site.",
		updated: "Última atualização: 13 de novembro de 2026",
		sections: [
			{
				h: "Licença",
				p: [
					"O WingDrive é distribuído sob a Licença Apache 2.0. Você pode usar, copiar, modificar e distribuir o software nos termos dessa licença. O texto da licença no repositório prevalece sobre qualquer coisa nesta página.",
				],
			},
			{
				h: "Seus dados e suas contas",
				p: [
					"Seus arquivos continuam seus. O WingDrive roda nos seus dispositivos e só age sob suas instruções. Ao conectar uma conta de nuvem, como Google Drive, Google Fotos ou OneDrive, você autoriza o WingDrive a agir nessa conta em seu nome e continua sujeito aos termos do próprio provedor.",
					"Você pode desconectar qualquer conta a qualquer momento em Configurações > Integrações. A forma como o WingDrive trata os dados das contas está na Política de Privacidade.",
				],
			},
			{
				h: "Uso aceitável",
				p: [
					"Não use o WingDrive para acessar contas ou arquivos que você não tem permissão de acessar, para violar a lei ou para violar os termos dos serviços de nuvem que você conecta.",
				],
			},
			{
				h: "Sem garantia",
				p: [
					"O WingDrive é fornecido \"no estado em que se encontra\", sem garantias de qualquer tipo. Operações de arquivo como mover, sincronizar e excluir podem perder dados se algo der errado. Mantenha backup do que for importante. Na medida permitida pela lei, os autores não respondem por danos ou perdas de dados decorrentes do uso do WingDrive.",
				],
			},
			{
				h: "Alterações",
				p: [
					"Estes termos podem mudar conforme o WingDrive evolui. A data no topo mostra a versão mais recente, e o histórico é público no repositório.",
				],
			},
			{
				h: "Contato",
				p: ["bernardo.gomes@bebitterbebetter.com.br"],
			},
		],
	},
	docs: {
		title: "Documentação",
		lead: "Instale o WingDrive, entenda os conceitos e aproveite ao máximo.",
		onThisPage: "Nesta página",
		edit: "Documentação técnica completa no GitHub",
		editPage: "Editar esta página",
		quickTitle: "Comece em três passos",
		quick: [
			{ slug: "installation", t: "Instale", d: "AUR, AppImage, .deb, instalador do Windows, APK para Android ou Docker." },
			{ slug: "first-run", t: "Adicione suas pastas", d: "Crie uma biblioteca e escolha as pastas que o WingDrive indexa." },
			{ slug: "explorer", t: "Encontre o caminho", d: "Visualizações, busca, Visualização Rápida, abas e atalhos." },
		],
		newTitle: "Novo na {v}",
		newText: "A busca da biblioteca encontra notas, issues e sessões das suas fontes junto com os arquivos, e o Android continua sincronizando em segundo plano.",
		newLink: "Buscar nas fontes",
		newHref: "/docs/adapters/#buscar-nas-suas-fontes",
		prev: "Anterior",
		next: "Próxima",
		search: "Filtrar páginas…",
	},
	notFound: {
		title: "Esta página voou para longe.",
		lead: "O endereço pode ter mudado. Tente a página inicial ou a documentação.",
		home: "Ir para o início",
	},
};

export const t: Record<Lang, Strings> = { en, pt };
