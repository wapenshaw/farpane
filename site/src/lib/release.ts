// The release that the page offers: the latest one that is out. site.yml passes its tag in
// FARPANE_TAG. A build without one, on a PC or for a change on main, takes the version in
// Cargo.toml, whose files may not be there yet.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

export const repo = "https://github.com/wapenshaw/farpane";

const next = readFileSync(resolve("../Cargo.toml"), "utf8").match(/^version = "(.+)"$/m)?.[1];
const tag = process.env.FARPANE_TAG || `v${next}`;
if (!/^v\d+\.\d+\.\d+$/.test(tag)) throw new Error(`FARPANE_TAG has to be like v1.2.3, not ${tag}`);
export const version = tag.slice(1);

const file = (name: string) => ({ name, url: `${repo}/releases/download/${tag}/${name}` });
export const files = {
  setup: file(`Farpane-${version}-x64.exe`),
  portable: file(`Farpane-${version}-x64-portable.zip`),
  appImage: file(`Farpane-${version}-x86_64.AppImage`),
  deb: file(`Farpane-${version}-amd64.deb`),
  rpm: file(`Farpane-${version}-x86_64.rpm`),
  flatpak: file(`Farpane-${version}-x86_64.flatpak`),
};
