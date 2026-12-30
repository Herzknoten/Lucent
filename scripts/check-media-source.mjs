// Self-check for src/lib/mediaSource.ts: node scripts/check-media-source.mjs
import assert from "node:assert/strict";
import { isBrowser, sourceName } from "../src/lib/mediaSource.ts";

const cases = {
  "Vivaldi.IPYFNCZ6UMABCDEFGHIJ234567": "Vivaldi",
  "Chrome": "Chrome",
  "MSEdge": "MSEdge",
  "Chrome._crx_cinhimbnkkaeohfgghhklpknlkffjgod": "Chrome",
  "308046B0AF4A39CB": "Firefox",
  "Spotify.exe": "Spotify",
  "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify": "Spotify",
  "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic": "ZuneMusic",
  "AppleInc.AppleMusicWin_nzyj5cx40ttqa!App": "AppleMusicWin",
  "com.squirrel.TIDAL.TIDAL": "TIDAL",
  "C:\\Apps\\foobar2000.exe": "Foobar2000",
  "Liner.exe": "Liner",
  "": "",
  "0123456789ABCDEF": "",
};
for (const [id, name] of Object.entries(cases)) assert.equal(sourceName(id), name, id);
for (const id of ["Vivaldi.IPYFNCZ6UMABCDEFGHIJ234567", "MSEdge", "308046B0AF4A39CB", "Chrome._crx_abcdefghijklmnopabcdefghijklmnop"]) assert.ok(isBrowser(id), id);
for (const id of ["Spotify.exe", "Liner.exe", ""]) assert.ok(!isBrowser(id), id);
console.log("media source: ok");
