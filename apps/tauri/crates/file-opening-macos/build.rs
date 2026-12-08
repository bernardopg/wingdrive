fn main() {
	#[cfg(target_os = "macos")]
	{
		swift_rs::SwiftLinker::new("11.0")
			.with_ios("11.0")
			.with_package("FileOpening", "./src-swift/")
			.link();
		// The unit test binary loads `@rpath/libswiftCore.dylib` but gets no rpath to the
		// system Swift runtime on its own. The library itself is not linked here, so this
		// reaches only the tests, not the app.
		println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
	}
}
