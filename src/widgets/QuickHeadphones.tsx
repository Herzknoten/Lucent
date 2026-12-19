// Build 163 (Richard, 2026-12-16): one click to use a pair of headphones. Each paired Bluetooth audio device is a chip
// in the status panel: click connects it and makes it the output; click the one in use to disconnect it.

import { Headphones } from "lucide-react";
import { useEffect, useState } from "react";
import { errorMessage, ipc } from "../lib/ipc";
import type { AudioState, BtDevice } from "../types/lucent";

const tidy = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, " ").trim();

/** Pure: the playback device that belongs to a Bluetooth device, by name (« Headphones (WH-1000XM4) »). The stereo
 *  one wins over its hands-free twin. */
export function outputFor(name: string, devices: AudioState["devices"]): AudioState["devices"][number] | null {
  const want = tidy(name);
  if (!want) return null;
  const hits = devices.filter((d) => tidy(d.name).includes(want));
  return hits.find((d) => !/hands.?free|headset/i.test(d.name)) ?? hits[0] ?? null;
}

const sleep = (ms: number) => new Promise((r) => window.setTimeout(r, ms));

export function QuickHeadphones({ open, audio, onAudio, preview }: { open: boolean; audio: AudioState; onAudio: (a: AudioState) => void; preview: boolean }) {
  const [list, setList] = useState<BtDevice[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = () =>
    ipc
      .bluetoothDevices()
      .then((d) => setList(d.filter((x) => x.paired && x.kind === "audio")))
      .catch(() => undefined);
  useEffect(() => {
    if (open && !preview) void load();
    // The panel opened: have the output list re-read too (a device plugged in meanwhile).
    if (open && !preview) void ipc.audioState().then(onAudio).catch(() => undefined);
  }, [open, preview]);
  if (list.length === 0) return null;

  const use = async (d: BtDevice) => {
    setBusy(d.id);
    setError(null);
    try {
      const mine = outputFor(d.name, audio.devices);
      if (d.connected && mine?.isDefault) {
        await ipc.bluetoothAudioConnect(d.id, false);
      } else {
        if (!d.connected) await ipc.bluetoothAudioConnect(d.id, true);
        // Its playback device appears a moment after the link is up.
        for (let i = 0; i < 16; i++) {
          const state = await ipc.audioState();
          const out = outputFor(d.name, state.devices);
          if (out) {
            onAudio(out.isDefault ? state : await ipc.audioSetDevice(out.id));
            break;
          }
          await sleep(500);
        }
      }
    } catch (e) {
      setError(errorMessage(e));
    }
    await load();
    setBusy(null);
  };

  return (
    <div className="flex flex-col gap-1" data-testid="quick-headphones">
      <div className="flex flex-wrap gap-1.5">
        {list.map((d) => {
          const inUse = d.connected && !!outputFor(d.name, audio.devices)?.isDefault;
          return (
            <button
              key={d.id}
              type="button"
              className="lb-ghost lb-focus max-w-full"
              data-tone={inUse ? "accent" : undefined}
              disabled={busy !== null}
              title={inUse ? `${d.name} is the output: click to disconnect` : d.connected ? `Play through ${d.name}` : `Connect ${d.name} and play through it`}
              onClick={() => void use(d)}
            >
              <Headphones size={12} className="shrink-0" />
              <span className="truncate">{busy === d.id ? "Connecting…" : d.name}</span>
              {d.battery != null && <span className="shrink-0 opacity-70">{d.battery}%</span>}
            </button>
          );
        })}
      </div>
      {error && <div className="text-[11px]" style={{ color: "var(--lb-red)" }}>{error}</div>}
    </div>
  );
}
