// CI already provisions the JDK for React Native's included Gradle build.
const fs = require('node:fs');
const path = require('node:path');

const home = process.env.JAVA_HOME;
if (!home || !/^JAVA_VERSION="17[."]/m.test(fs.readFileSync(path.join(home, 'release'), 'utf8'))) {
	throw new Error('Provision JDK 17 before configuring the React Native Gradle plugin');
}
const manifest = require.resolve('@react-native/gradle-plugin/package.json', {
	paths: [require.resolve('react-native/package.json')]
});
const file = path.join(path.dirname(manifest), 'settings.gradle.kts');
const source = fs.readFileSync(file, 'utf8');
const resolver = /^plugins \{ id\("org\.gradle\.toolchains\.foojay-resolver-convention"\)\.version\("1\.0\.0"\) \}\r?$/m;
if (source.includes('foojay-resolver-convention')) {
	if (!resolver.test(source)) {
		throw new Error('Review the updated Foojay plugin declaration before changing JDK provisioning');
	}
	// Bun can hard-link installed packages to its global cache.
	const temporary = file + '.wing-tmp';
	fs.writeFileSync(temporary, source.replace(resolver, ''), {flag: 'wx'});
	fs.renameSync(temporary, file);
}
