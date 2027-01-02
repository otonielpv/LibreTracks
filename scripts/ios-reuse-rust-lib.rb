#!/usr/bin/env ruby
# frozen_string_literal: true

# Stops a CI build from compiling the Rust code twice.
#
# `tauri ios build` runs xcodebuild twice, `build` and then `archive`, and each
# one runs the "Build Rust Code" phase. The second pass took 4 to 7 minutes,
# about as long as compiling libretracks-desktop did in the first one, for a
# libapp.a made from the same sources.
#
# The wrapped phase leaves a stamp after a successful compile, and the archive
# (ACTION=install) reuses gen/apple/Externals/<arch>/<configuration>/libapp.a
# when that stamp belongs to this same run of the workflow. Anything else
# (no stamp, another run, a missing library) compiles as always. Outside GitHub
# Actions there is no run id and nothing is ever reused: archiving from Xcode
# after editing the code must not ship the old library.
#
# xcodebuild hides the output of a phase that succeeds in the archive, so the
# reuse also leaves `.rust-lib-reused` next to the stamp for the workflow to
# check.
#
# Run after `tauri ios init` and before `tauri ios build`. Idempotent.
#
#   ruby scripts/ios-reuse-rust-lib.rb <path/to/App.xcodeproj>

require 'xcodeproj'

PHASE_NAME = 'Build Rust Code'
MARKER = '# libretracks: reuse the Rust library in the archive'

PROLOGUE = <<~SH
  #{MARKER}
  set -e
  lt_stamp="${SRCROOT}/.rust-lib-built"
  lt_build="${GITHUB_RUN_ID:-}-${GITHUB_RUN_ATTEMPT:-}-${PLATFORM_NAME}-${CONFIGURATION}-${ARCHS}"
  if [ -n "${GITHUB_RUN_ID:-}" ] && [ "${ACTION}" = "install" ] \\
    && [ "$(cat "$lt_stamp" 2>/dev/null)" = "$lt_build" ] \\
    && [ -s "${SRCROOT}/Externals/${ARCHS}/${CONFIGURATION}/libapp.a" ]; then
    echo "Reusing the libapp.a compiled earlier in this run"
    touch "${SRCROOT}/.rust-lib-reused"
    exit 0
  fi
  rm -f "$lt_stamp"
SH

EPILOGUE = <<~SH
  if [ -n "${GITHUB_RUN_ID:-}" ]; then
    printf '%s' "$lt_build" > "$lt_stamp"
  fi
SH

project_path = ARGV[0]
abort 'usage: ios-reuse-rust-lib.rb <App.xcodeproj>' if project_path.nil?

project = Xcodeproj::Project.open(project_path)

target = project.targets.find do |candidate|
  candidate.product_type == 'com.apple.product-type.application'
end
abort 'no application target in the generated project' if target.nil?

phase = target.shell_script_build_phases.find { |candidate| candidate.name == PHASE_NAME }
abort "no '#{PHASE_NAME}' phase in the generated project" if phase.nil?

if phase.shell_script.include?(MARKER)
  puts "'#{PHASE_NAME}' already reuses the library"
else
  phase.shell_script = "#{PROLOGUE}#{phase.shell_script.chomp}\n#{EPILOGUE}"
  project.save
  puts "'#{PHASE_NAME}' will compile once per run"
end
