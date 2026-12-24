const { getDefaultConfig } = require("expo/metro-config");
const { withNativewind } = require("nativewind/metro");
const fs = require("fs");
const path = require("path");

const projectRoot = __dirname;
const workspaceRoot = path.resolve(projectRoot, "../..");
const wingTokensRoot = path.dirname(
	require.resolve("@wingdrive/tokens/raw-colors", { paths: [projectRoot, workspaceRoot] })
);
const wingTokensNodeModules = path.resolve(wingTokensRoot, "node_modules");

const existingPaths = (paths) => [...new Set(paths.filter((filePath) => fs.existsSync(filePath)))];

const config = getDefaultConfig(projectRoot);

// Watch only the app sources and hoisted workspace deps Metro needs to resolve.
// Expo Router can resolve to files in the hoisted Bun node_modules tree.
config.watchFolders = existingPaths([
	path.resolve(projectRoot, "src"),
	path.resolve(workspaceRoot, "packages"),
	path.resolve(workspaceRoot, "node_modules"),
	wingTokensRoot,
	wingTokensNodeModules,
]);

// Configure resolver for monorepo and SVG support
config.resolver = {
	...config.resolver,

	// Treat SVG as source files (not assets)
	sourceExts: [...config.resolver.sourceExts, "svg"],
	assetExts: config.resolver.assetExts.filter((ext) => ext !== "svg"),

	// Critical for Bun monorepo - resolve node_modules from local and workspace root
	// Local node_modules takes priority to ensure correct React version
	nodeModulesPaths: existingPaths([
		path.resolve(projectRoot, "node_modules"),
		path.resolve(workspaceRoot, "node_modules"),
		wingTokensNodeModules,
	]),

	// Exclude build outputs
	blockList: [
		/\/apps\/mobile\/ios\/build\/.*/,
		/\/apps\/mobile\/android\/build\/.*/,
	],

	// Dynamically resolve React/React Native from wherever the package manager installed them
	extraNodeModules: {
		"@wingdrive/tokens": wingTokensRoot,
		react: path.dirname(require.resolve("react/package.json", { paths: [projectRoot, workspaceRoot] })),
		"react-native": path.dirname(
			require.resolve("react-native/package.json", { paths: [projectRoot, workspaceRoot] })
		),
	},
};

// The drawings of packages/assets/icons in the colors of the brand. scripts/brand-icons.mjs writes them.
const sharedIcons = path.resolve(workspaceRoot, "packages/assets/icons");
const brandIcons = path.resolve(projectRoot, "assets/icons");
const brandIcon = (filePath) => {
	const branded = path.join(brandIcons, path.basename(filePath));
	return fs.realpathSync(path.dirname(filePath)) === sharedIcons && fs.existsSync(branded) ? branded : filePath;
};

// Bun's isolated installs give workspace packages and some dependencies their own copies (ts-client's
// @tanstack/react-query, expo-router's react-native-screens). Two copies break React context ("No
// QueryClient set") or run JS against a different native version, so every package the app depends
// on resolves from the app, whoever imports it.
const singletons = Object.keys(require("./package.json").dependencies);
config.resolver.resolveRequest = (context, moduleName, platform) => {
	const isSingleton = singletons.some((name) => moduleName === name || moduleName.startsWith(`${name}/`));
	const resolution = context.resolveRequest(
		isSingleton ? { ...context, originModulePath: path.join(projectRoot, "package.json") } : context,
		moduleName,
		platform
	);
	return resolution.type === "assetFiles" ? { ...resolution, filePaths: resolution.filePaths.map(brandIcon) } : resolution;
};

// SVG transformer for @wingdrive/assets SVGs
config.transformer = {
	...config.transformer,
	babelTransformerPath: require.resolve("react-native-svg-transformer"),
	getTransformOptions: async () => ({
		transform: {
			experimentalImportSupport: false,
			inlineRequires: true,
		},
	}),
};

// Add NativeWind support
module.exports = withNativewind(config);
