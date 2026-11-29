require 'json'

package = JSON.parse(File.read(File.join(__dir__, '../package.json')))

Pod::Spec.new do |s|
  s.name           = 'WingMobileCore'
  s.version        = package['version']
  s.summary        = 'WingDrive Mobile Core - Embedded Rust core for React Native'
  s.license        = 'Apache-2.0'
  s.authors        = 'WingDrive contributors'
  s.homepage       = 'https://github.com/bernardopg/wingdrive'
  s.platforms      = { :ios => '18.0' }
  s.swift_version  = '5.4'
  s.source         = { git: '' }
  s.static_framework = true

  s.dependency 'ExpoModulesCore'

  s.source_files = "**/*.{h,m,mm,swift,hpp,cpp}"

  # Build Rust library automatically before compilation
  # Commented out - use `cargo xtask build-mobile` to build manually
  # s.script_phase = {
  #   :name => "Build WingDrive Mobile Core",
  #   :script => "exec \"${PODS_TARGET_SRCROOT}/build-rust.sh\"",
  #   :execution_position => :before_compile,
  #   :input_files => ["${PODS_TARGET_SRCROOT}/../core/Cargo.toml", "${PODS_TARGET_SRCROOT}/../core/src/lib.rs"],
  #   :output_files => [
  #     "${PODS_TARGET_SRCROOT}/libs/device/libwing_mobile_core.a",
  #     "${PODS_TARGET_SRCROOT}/libs/simulator/libwing_mobile_core.a"
  #   ]
  # }

  # Link the built Rust static library
  libs_dir = File.expand_path('libs', __dir__)

  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
    'SWIFT_COMPILATION_MODE' => 'wholemodule'
  }

  # A static Rust library does not carry its native dependencies. rustc prints them
  # (--print native-static-libs) and the build writes them next to the library.
  native_libs_file = File.join(libs_dir, 'device', 'native-static-libs.txt')
  native_libs = File.exist?(native_libs_file) ? File.read(native_libs_file).strip : ''
  native_libs = '-framework SystemConfiguration -framework Security -framework CoreFoundation -lresolv -lc++' if native_libs.empty?

  # xcconfig propagates to consuming targets (the main app)
  # This ensures the library is found and linked when building the app
  s.xcconfig = {
    "LIBRARY_SEARCH_PATHS[sdk=iphoneos*]" => "$(inherited) \"#{libs_dir}/device\"",
    "LIBRARY_SEARCH_PATHS[sdk=iphonesimulator*]" => "$(inherited) \"#{libs_dir}/simulator\"",
    "OTHER_LDFLAGS" => "$(inherited) -lwing_mobile_core #{native_libs}"
  }
end
