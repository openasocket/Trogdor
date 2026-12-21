# Homebrew Cask template for the macOS Apple Silicon disk image.
#
# This file is not a live tap. Publish it only after a drafted GitHub Release
# exists for the same version as Cargo.toml:
#
# 1. Open the draft release created by .github/workflows/release.yml.
# 2. Copy the SHA256SUMS digest of Trogdor-<version>-macos-arm64.dmg
#    (64 hex digits, two spaces, then that basename) over the sha256
#    placeholder below.
# 3. Copy this file to Casks/trogdor.rb in a Homebrew tap.
# 4. brew tap <user>/trogdor
#    brew install --cask trogdor
#
# The cask installs Trogdor.app and links the CLI that the app bundle ships at
# Trogdor.app/Contents/MacOS/trogdor. The in-app updater reads the matching
# trogdor-<version>-macos-arm64.tar.gz from the same release, not this DMG.

cask "trogdor" do
  version "0.1.13"
  # Replace with the SHA256SUMS digest before tap publish. This is not a real digest.
  sha256 "PLACEHOLDER_SHA256_FROM_SHA256SUMS"

  url "https://github.com/openasocket/Trogdor/releases/download/v#{version}/Trogdor-#{version}-macos-arm64.dmg"
  name "Trogdor"
  desc "A local account monitor and router for AI command-line tools"
  homepage "https://github.com/openasocket/Trogdor"

  app "Trogdor.app"
  binary "#{appdir}/Trogdor.app/Contents/MacOS/trogdor"

  zap trash: "~/Library/Application Support/dev.Trogdor.Trogdor"
end
