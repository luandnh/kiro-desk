cask "kiro-desk" do
  version "1.6.0"
  sha256 "5d21f6b226dcf15814e0e39b99070e6bed27c1852734554c6bd16d9bc3ff4ae8"

  url "https://github.com/luandnh/kiro-desk/releases/download/v#{version}/Kiro.Desk_#{version}_aarch64.dmg",
      verified: "github.com/luandnh/kiro-desk/"
  name "Kiro Desk"
  desc "Native Tauri v2 desktop workspace for kiro-cli over ACP"
  homepage "https://github.com/luandnh/kiro-desk"

  depends_on macos: ">= :ventura"

  app "Kiro Desk.app"

  postflight do
    system_command "/usr/bin/xattr",
                   args: ["-cr", "#{appdir}/Kiro Desk.app"],
                   sudo: false
  end

  zap trash: [
    "~/.config/kiro-desk",
    "~/.kiro-desk",
  ]
end
