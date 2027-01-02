#!/usr/bin/env ruby
# frozen_string_literal: true

# Stops a CI build from compiling the Rust code twice.
#
# `tauri ios build` runs xcodebuild twice, `build` and then `archive`, and each
# one runs the "Build Rust Code" phase. The second pass took 4 to 7 minutes,
# about as long as compiling libretracks-desktop did in the first one, for a
# libapp.a made from the same sources.
#
# The wrapped phase leaves a stamp after a successful compile, and the next pass
# of the same run reuses gen/apple/Externals/<arch>/<configuration>/libapp.a.
# No stamp, another SDK or a missing library compile as always.
#
# The run id is written into the phase here instead of being read by it: Tauri
# starts xcodebuild with a reduced environment, and the GITHUB_* variables do
# not seem to reach the phase (the first version read them and never reused
# anything). Outside GitHub Actions this script changes nothing: archiving from
# Xcode after editing the code must not ship the old library.
#
# xcodebuild hides the output of a phase that succeeds in the archive, so every
# pass writes what it did to `.rust-lib.log` for the workflow to print.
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
  lt_log="${SRCROOT}/.rust-lib.log"
  lt_lib="${SRCROOT}/Externals/${ARCHS}/${CONFIGURATION}/libapp.a"
  lt_build="#{ENV['GITHUB_RUN_ID']}-${PLATFORM_NAME}-${CONFIGURATION}-${ARCHS}"
  lt_found="$(cat "$lt_stamp" 2>/dev/null || true)"
  echo "ACTION=${ACTION} build=$lt_build stamp=$lt_found lib=$([ -s "$lt_lib" ] && echo yes || echo no)" >> "$lt_log"
  if [ "$lt_found" = "$lt_build" ] && [ -s "$lt_lib" ]; then
    echo "reused" >> "$lt_log"
    exit 0
  fi
  rm -f "$lt_stamp"
SH

EPILOGUE = <<~SH
  printf '%s' "$lt_build" > "$lt_stamp"
  echo "compiled" >> "$lt_log"
SH

if ENV['GITHUB_RUN_ID'].to_s.empty?
  puts 'Not running in GitHub Actions: the Rust phase stays as generated'
  exit
end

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
