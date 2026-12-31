import { useState, type ReactNode } from "react";
import { useMutation } from "@tanstack/react-query";
import { create } from "zustand";
import { ChevronDown, CircleCheck, CircleAlert, FolderOpen, LoaderCircle, PlugZap, Sparkles } from "lucide-react";

import type { ProviderInput } from "@/bindings/ProviderInput";
import type { ProviderView } from "@/bindings/ProviderView";
import type { Sections } from "@/bindings/Sections";
import type { SourceConfig } from "@/bindings/SourceConfig";
import { call, IpcCallError, isTauri } from "@/lib/ipc";
import { queryClient, queryKeys } from "@/lib/queryClient";
import { Button } from "@/ui/Button";
import { useImportCard } from "./ImportCard";
import { cn } from "@/ui/cn";
import { Dialog } from "@/ui/Dialog";
import { Switch } from "@/ui/primitives";
import { SegmentedTabs } from "@/ui/Tabs";

/** Opens the add/edit dialog from anywhere (empty states, the Sources card). */
export const useSourceDialog = create<{ open: boolean; editing: ProviderView | null; show: (p?: ProviderView) => void; hide: () => void }>()(
  (set) => ({
    open: false,
    editing: null,
    show: (p) => set({ open: true, editing: p ?? null }),
    hide: () => set({ open: false, editing: null }),
  }),
);

export type Mode = "url" | "file" | "xtream" | "stalker";

/**
 * Player identities the user may pick when a provider asks for one. Nothing
 * is chosen automatically: the default is TUNR's own identity.
 */
const USER_AGENTS = {
  vlc: "VLC/3.0.21 LibVLC/3.0.21",
  kodi: "Kodi/21.2 (Windows NT 10.0; Win64; x64) App_Bitness/64 Version/21.2",
} as const;
type UaPreset = "default" | keyof typeof USER_AGENTS | "custom";

function uaPreset(ua: string): UaPreset {
  if (!ua.trim()) return "default";
  const hit = (Object.keys(USER_AGENTS) as (keyof typeof USER_AGENTS)[]).find((k) => USER_AGENTS[k] === ua.trim());
  return hit ?? "custom";
}

const ALL_SECTIONS: Sections = { live: true, movies: true, series: true };

/**
 * Account details in an Xtream-style playlist link (`…/get.php?username=…&password=…`),
 * so the source can be added as an Xtream account instead.
 */
export function xtreamFromUrl(raw: string): { server: string; username: string; password: string } | null {
  let u: URL;
  try {
    u = new URL(raw.trim());
  } catch {
    return null;
  }
  const api = /\/(get|player_api)\.php$/i;
  if (!/^https?:$/.test(u.protocol) || !api.test(u.pathname)) return null;
  const username = u.searchParams.get("username");
  const password = u.searchParams.get("password");
  if (!username || !password) return null;
  return { server: u.origin + u.pathname.replace(api, ""), username, password };
}

const MAC = /^([0-9a-f]{2}[:-]?){5}[0-9a-f]{2}$/i;

/** Header names whose values are credentials: kept in the OS vault, never in settings. */
const SECRET_HEADERS = /^(authorization|cookie|proxy-authorization|x-api-key)$/i;

const INPUT =
  "focus-ring h-control w-full min-w-0 rounded-md border border-line bg-[rgb(var(--rgb-bg)/0.5)] px-3 text-sm placeholder:text-ink-4 hover:border-line-2 focus:border-gold-line";

function Field({ label, hint, error, children }: { label: string; hint?: string; error?: string | null; children: ReactNode }) {
  return (
    <label className="flex flex-col gap-1.5">
      <span className="text-xs font-medium text-ink-2">{label}</span>
      {children}
      {error ? (
        <span role="alert" className="text-2xs text-danger">
          {error}
        </span>
      ) : (
        hint && <span className="text-2xs text-ink-4">{hint}</span>
      )}
    </label>
  );
}

function parseHeaders(text: string): [string, string][] {
  return text
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean)
    .map((l) => {
      const i = l.indexOf(":");
      return i > 0 ? ([l.slice(0, i).trim(), l.slice(i + 1).trim()] as [string, string]) : null;
    })
    .filter((x): x is [string, string] => x !== null && x[0] !== "");
}

function errorText(e: unknown): string {
  if (e instanceof IpcCallError) return e.message;
  return e instanceof Error ? e.message : String(e);
}

export interface Form {
  mode: Mode;
  name: string;
  url: string;
  path: string;
  server: string;
  username: string;
  password: string;
  /** Stalker portal: the device MAC address (secret). */
  mac: string;
  userAgent: string;
  referer: string;
  origin: string;
  headers: string;
  /** Catalog parts to import. */
  sections: Sections;
}

function initialForm(p: ProviderView | null): Form {
  const c = (p?.config ?? {}) as Partial<SourceConfig>;
  const profile = c.profile;
  return {
    mode: p?.kind === "xtream" ? "xtream" : p?.kind === "stalker" ? "stalker" : c.path ? "file" : "url",
    name: p?.name ?? "",
    url: "",
    path: c.path ?? "",
    server: c.server ?? "",
    username: c.username ?? "",
    password: "",
    mac: "",
    userAgent: profile?.userAgent ?? "",
    referer: profile?.referer ?? "",
    origin: profile?.origin ?? "",
    headers: (profile?.headers ?? []).map(([k, v]) => `${k}: ${v}`).join("\n"),
    sections: { ...ALL_SECTIONS, ...c.sections },
  };
}

/** Builds the provider input; secrets go only in `secret` (stored in the OS vault). */
export function toInput(f: Form, editing: boolean): ProviderInput {
  const all = parseHeaders(f.headers);
  const plainHeaders = all.filter(([k]) => !SECRET_HEADERS.test(k));
  const secretHeaders = all.filter(([k]) => SECRET_HEADERS.test(k));
  const config: SourceConfig = {
    url: null,
    path: f.mode === "file" ? f.path.trim() : null,
    server: f.mode === "xtream" || f.mode === "stalker" ? f.server.trim() : null,
    username: f.mode === "xtream" ? f.username.trim() : null,
    profile: {
      userAgent: f.userAgent.trim() || null,
      referer: f.referer.trim() || null,
      origin: f.origin.trim() || null,
      headers: plainHeaders,
    },
    sections: f.sections,
  };
  // Playlist URLs often carry credentials or tokens, so the whole URL is secret.
  const secretParts = {
    url: f.mode === "url" && f.url.trim() ? f.url.trim() : null,
    password: f.mode === "xtream" && f.password ? f.password : null,
    mac: f.mode === "stalker" && f.mac.trim() ? f.mac.trim() : null,
    headers: secretHeaders,
  };
  const changed = secretParts.url !== null || secretParts.password !== null || secretParts.mac !== null || secretHeaders.length > 0;
  // On edit, an empty secret keeps the stored one.
  const secret = changed || !editing ? secretParts : null;
  const host =
    f.server
      .trim()
      .replace(/^https?:\/\//, "")
      .split("/")[0] ?? "";
  const fallbackName = f.mode === "xtream" || f.mode === "stalker" ? host : f.mode === "file" ? (f.path.split(/[\\/]/).pop() ?? "") : "Playlist";
  const kind = f.mode === "xtream" ? "xtream" : f.mode === "stalker" ? "stalker" : "m3u";
  return { kind, name: f.name.trim() || fallbackName || "Source", config, secret };
}

/**
 * What is wrong with a typed address, if anything (same rules as the
 * backend). An empty one is not wrong yet: the buttons just stay off.
 */
export function addressProblem(raw: string, mode: Mode): string | null {
  const text = raw.trim();
  if (!text) return null;
  const example = mode === "url" ? "https://example.com/playlist.m3u" : "http://provider.example:8080";
  if (/\s/.test(text)) return "An address can't contain spaces.";
  // A server may be typed without http://; a playlist link may not.
  const full = text.includes("://") || mode === "url" ? text : `http://${text}`;
  if (!/^https?:\/\//i.test(full)) return `Start the address with http:// or https://, like ${example}.`;
  try {
    if (new URL(full).hostname) return null;
  } catch {
    // Not an address.
  }
  return `This is not a valid address. It should look like ${example}.`;
}

function validate(f: Form, editing: boolean): string | null {
  if (!f.sections.live && !f.sections.movies && !f.sections.series) return "Choose at least one of Live TV, Movies or Series.";
  if (f.mode === "url" && !editing && !f.url.trim()) return "Enter the playlist address (http:// or https://).";
  const bad = f.mode === "url" ? addressProblem(f.url, f.mode) : f.mode === "file" ? null : addressProblem(f.server, f.mode);
  if (bad) return bad;
  if (f.mode === "file" && !f.path.trim()) return "Enter the full path of the playlist file.";
  if (f.mode === "xtream") {
    if (!f.server.trim()) return "Enter the server address.";
    if (!f.username.trim()) return "Enter the user name.";
    if (!editing && !f.password) return "Enter the password.";
  }
  if (f.mode === "stalker") {
    if (!f.server.trim()) return "Enter the portal address.";
    if ((!editing || f.mac.trim()) && !MAC.test(f.mac.trim())) return "Enter the MAC address, like 00:1A:79:12:34:56.";
  }
  return null;
}

export function SourceDialog() {
  const { open, editing, hide } = useSourceDialog();
  if (!open) return null;
  // Remount per open so the form starts from the edited source.
  return <SourceForm key={editing?.id ?? "new"} editing={editing} onClose={hide} />;
}

/** State and actions of the add/edit source form, shared by the dialog and the welcome page. */
export function useSourceForm(editing: ProviderView | null, onDone: () => void, initialMode?: Mode) {
  const [f, setF] = useState<Form>(() => ({ ...initialForm(editing), ...(initialMode && !editing ? { mode: initialMode } : {}) }));
  const [advanced, setAdvanced] = useState(
    () => !!(f.userAgent || f.referer || f.origin || f.headers) || !(f.sections.live && f.sections.movies && f.sections.series),
  );
  const [ua, setUa] = useState<UaPreset>(() => uaPreset(f.userAgent));
  /** The link the user chose to keep as M3U (no Xtream suggestion for it). */
  const [keptAsM3u, setKeptAsM3u] = useState<string | null>(null);
  const set =
    <K extends keyof Form>(k: K) =>
    (v: Form[K]) =>
      setF((s) => ({ ...s, [k]: v }));
  const problem = validate(f, !!editing);

  const test = useMutation({ mutationFn: () => call("source_test", { input: toInput(f, !!editing), existingId: editing?.id ?? null }) });
  const save = useMutation({
    mutationFn: async () => {
      const input = toInput(f, !!editing);
      if (!editing) {
        // Starts the first import; a playlist just added is the one shown.
        const created = await call("provider_create", { input });
        await call("provider_set_default", { id: created.id });
        return created;
      }
      const updated = await call("provider_update", { id: editing.id, input });
      for (const p of updated.playlists) await call("source_refresh", { playlistId: p.id });
      return updated;
    },
    onSuccess: (provider) => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.providers });
      const first = provider.playlists[0];
      if (first) useImportCard.getState().show(first.id);
      onDone();
    },
  });
  const setMode = (m: Mode) => {
    set("mode")(m);
    test.reset();
  };
  const submit = () => {
    if (!problem) save.mutate();
  };
  const chooseUa = (preset: UaPreset) => {
    setUa(preset);
    if (preset === "default") set("userAgent")("");
    else if (preset !== "custom") set("userAgent")(USER_AGENTS[preset]);
  };
  const xtream = f.mode === "url" && !editing && keptAsM3u !== f.url ? xtreamFromUrl(f.url) : null;
  /** Switches an Xtream-style link to an Xtream account (same server and credentials). */
  const useXtream = () => {
    if (!xtream) return;
    setF((s) => ({ ...s, mode: "xtream", url: "", ...xtream }));
    test.reset();
  };
  const keepM3u = () => setKeptAsM3u(f.url);
  return { f, set, setMode, problem, advanced, setAdvanced, ua, chooseUa, xtream, useXtream, keepM3u, test, save, submit, editing };
}

export type SourceFormState = ReturnType<typeof useSourceForm>;

/** Source types offered: all when adding, only the edited source's own kind when editing. */
export function sourceModes(editing: ProviderView | null): { value: Mode; label: string }[] {
  const all: { value: Mode; label: string }[] = [
    { value: "url", label: "Playlist URL" },
    { value: "file", label: "Playlist file" },
    { value: "xtream", label: "Xtream Codes" },
    { value: "stalker", label: "Stalker portal" },
  ];
  if (!editing) return all;
  // A source keeps its kind: an M3U source may switch between link and file only.
  return all.filter((m) => (editing.kind === "m3u" ? m.value === "url" || m.value === "file" : m.value === editing.kind));
}

function SourceForm({ editing, onClose }: { editing: ProviderView | null; onClose: () => void }) {
  const form = useSourceForm(editing, onClose);
  const { problem, test, save } = form;
  const modes = sourceModes(editing);

  return (
    <Dialog
      open
      onClose={onClose}
      title={editing ? `Edit ${editing.name}` : "Add a source"}
      description="Use only playlists and accounts you are authorised to use. Passwords and credential-bearing URLs are kept in Windows Credential Manager."
      footer={
        <>
          <Button
            icon={test.isPending ? <LoaderCircle size={14} className="animate-spin" /> : <PlugZap size={14} />}
            disabled={!!problem || test.isPending}
            onClick={() => test.mutate()}
            className="mr-auto"
          >
            Test connection
          </Button>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" disabled={!!problem || save.isPending} onClick={() => save.mutate()}>
            {editing ? "Save and refresh" : "Add and import"}
          </Button>
        </>
      }
    >
      <SourceFields
        form={form}
        tabs={modes.length > 1 ? <SegmentedTabs label="Source type" size="sm" value={form.f.mode} onChange={form.setMode} items={modes} /> : null}
      />
    </Dialog>
  );
}

/** The form's fields, request settings and test/save status; the host supplies the type tabs and buttons. */
export function SourceFields({
  form,
  tabs,
  nameHint = "Shown in the sidebar and source list.",
}: {
  form: SourceFormState;
  tabs?: ReactNode;
  nameHint?: string;
}) {
  const { f, set, editing, advanced, setAdvanced, ua, chooseUa, xtream, useXtream, keepM3u, test, save, submit } = form;
  // Shown once the field is left, so nobody is corrected mid-word.
  const [left, setLeft] = useState<string | null>(null);
  const address = f.mode === "url" ? f.url : f.server;
  const addressError = left === f.mode ? addressProblem(address, f.mode) : null;
  const addressField = { onBlur: () => setLeft(f.mode), "aria-invalid": !!addressError };
  const section = (k: keyof Sections) => (on: boolean) => set("sections")({ ...f.sections, [k]: on });
  return (
    <form
      className="flex flex-col gap-4 pt-1"
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      {tabs}
      <Field label="Name" hint={nameHint}>
        <input className={INPUT} value={f.name} onChange={(e) => set("name")(e.target.value)} placeholder="My provider" />
      </Field>

      {f.mode === "url" && (
        <Field
          label="Playlist address"
          error={addressError}
          hint={
            editing
              ? "Leave empty to keep the stored address."
              : "M3U or M3U Plus. Xtream-style get.php links are detected and verified automatically."
          }
        >
          <input
            className={INPUT}
            value={f.url}
            onChange={(e) => set("url")(e.target.value)}
            {...addressField}
            placeholder={editing ? "•••••• (stored securely)" : "https://example.com/playlist.m3u"}
            spellCheck={false}
            autoComplete="off"
          />
        </Field>
      )}
      {xtream && (
        <div role="note" className="animate-fade-in rounded-lg border border-gold-line bg-gold-soft px-3.5 py-3 text-sm">
          <div className="flex items-center gap-2 font-semibold text-ink">
            <Sparkles size={15} className="shrink-0 text-gold" />
            This link looks like an Xtream account
          </div>
          <p className="mt-1 text-xs text-ink-2">Importing it as Xtream enables:</p>
          <ul className="mt-1 list-disc space-y-0.5 pl-5 text-xs text-ink-2 marker:text-gold">
            <li>Movies and Series browsing, with episodes loaded on demand</li>
            <li>The TV guide found and imported automatically</li>
            <li>Faster, more reliable imports (sections load in parallel)</li>
          </ul>
          <div className="mt-3 flex flex-wrap gap-2">
            <Button size="sm" variant="primary" onClick={useXtream}>
              Use Xtream (recommended)
            </Button>
            <Button size="sm" variant="ghost" onClick={keepM3u}>
              Import as M3U anyway
            </Button>
          </div>
        </div>
      )}
      {f.mode === "file" && (
        <Field label="Playlist file" hint="An .m3u or .m3u8 file on this computer: browse for it, or paste its full path.">
          <div className="flex gap-2">
            <input
              className={cn(INPUT, "min-w-0 flex-1")}
              value={f.path}
              onChange={(e) => set("path")(e.target.value)}
              placeholder="C:\\Users\\me\\Downloads\\playlist.m3u"
              spellCheck={false}
            />
            <Button
              type="button"
              variant="secondary"
              icon={<FolderOpen size={15} />}
              disabled={!isTauri()}
              onClick={() =>
                void call("pick_playlist_file")
                  .then((path) => path && set("path")(path))
                  .catch(() => undefined)
              }
            >
              Browse…
            </Button>
          </div>
        </Field>
      )}
      {f.mode === "xtream" && (
        <>
          <Field label="Server" error={addressError}>
            <input
              className={INPUT}
              value={f.server}
              onChange={(e) => set("server")(e.target.value)}
              {...addressField}
              placeholder="http://provider.example:8080"
              spellCheck={false}
            />
          </Field>
          <div className="grid grid-cols-2 gap-3">
            <Field label="User name">
              <input className={INPUT} value={f.username} onChange={(e) => set("username")(e.target.value)} autoComplete="off" spellCheck={false} />
            </Field>
            <Field label="Password" {...(editing ? { hint: "Leave empty to keep the stored password." } : {})}>
              <input
                className={INPUT}
                type="password"
                value={f.password}
                onChange={(e) => set("password")(e.target.value)}
                autoComplete="new-password"
              />
            </Field>
          </div>
        </>
      )}
      {f.mode === "stalker" && (
        <>
          <Field label="Portal address" error={addressError} hint="The portal URL your provider gave you, often ending in /c/.">
            <input
              className={INPUT}
              value={f.server}
              onChange={(e) => set("server")(e.target.value)}
              {...addressField}
              placeholder="http://portal.example:8080/c/"
              spellCheck={false}
            />
          </Field>
          <Field
            label="MAC address"
            hint={
              editing
                ? "Leave empty to keep the stored address."
                : "The device address registered with your provider. Kept in Windows Credential Manager."
            }
          >
            <input
              className={cn(INPUT, "font-mono")}
              value={f.mac}
              onChange={(e) => set("mac")(e.target.value)}
              placeholder={editing ? "•••••• (stored securely)" : "00:1A:79:12:34:56"}
              autoComplete="off"
              spellCheck={false}
            />
          </Field>
        </>
      )}

      <button
        type="button"
        onClick={() => setAdvanced((a) => !a)}
        aria-expanded={advanced}
        className="focus-ring flex items-center gap-1.5 self-start rounded-sm text-xs font-medium text-ink-3 hover:text-ink"
      >
        <ChevronDown size={14} className={cn("transition-transform", advanced ? "" : "-rotate-90")} />
        Advanced options
      </button>
      {advanced && (
        <div className="flex flex-col gap-3 rounded-lg border border-line p-3">
          <div className="flex flex-col gap-1.5">
            <span className="text-xs font-medium text-ink-2">Import</span>
            <div className="grid grid-cols-3 gap-2">
              {(
                [
                  ["live", "Live TV"],
                  ["movies", "Movies"],
                  ["series", "Series"],
                ] as const
              ).map(([k, label]) => (
                <div key={k} className="flex items-center justify-between gap-2 rounded-md border border-line px-2.5 py-2 text-sm">
                  <span>{label}</span>
                  <Switch label={`Import ${label}`} checked={f.sections[k]} onChange={section(k)} />
                </div>
              ))}
            </div>
            <span className="text-2xs text-ink-4">Skipping what you never watch makes imports faster and lighter.</span>
          </div>
          <div className="flex flex-col gap-1.5">
            <span className="text-xs font-medium text-ink-2">User-Agent</span>
            <SegmentedTabs
              label="User-Agent"
              size="sm"
              value={ua}
              onChange={chooseUa}
              items={[
                { value: "default", label: "Default" },
                { value: "vlc", label: "VLC" },
                { value: "kodi", label: "Kodi" },
                { value: "custom", label: "Custom" },
              ]}
            />
            {ua === "custom" && (
              <input
                className={INPUT}
                aria-label="Custom User-Agent"
                value={f.userAgent}
                onChange={(e) => set("userAgent")(e.target.value)}
                placeholder="Player identity your provider asked for"
                spellCheck={false}
              />
            )}
            <span className="text-2xs text-ink-4">
              Only change this if your provider asks for a specific player. It applies to the playlist, API calls and playback.
            </span>
          </div>
          <div className="grid grid-cols-2 gap-3">
            <Field label="Referer">
              <input className={INPUT} value={f.referer} onChange={(e) => set("referer")(e.target.value)} spellCheck={false} />
            </Field>
            <Field label="Origin">
              <input className={INPUT} value={f.origin} onChange={(e) => set("origin")(e.target.value)} spellCheck={false} />
            </Field>
          </div>
          <Field label="Extra headers" hint="One per line, as Name: value. Authorization and Cookie values are stored in the vault.">
            <textarea
              className={cn(INPUT, "h-20 resize-none py-2 font-mono text-xs")}
              value={f.headers}
              onChange={(e) => set("headers")(e.target.value)}
              spellCheck={false}
            />
          </Field>
        </div>
      )}

      {(test.data || test.error || save.error) && (
        <div
          role="status"
          className={cn(
            "flex items-start gap-2 rounded-lg border px-3 py-2.5 text-sm",
            test.data && !test.error && !save.error ? "border-gold-line bg-gold-soft text-ink" : "border-line-2 text-ink-2",
          )}
        >
          {test.data && !save.error ? (
            <CircleCheck size={16} className="mt-0.5 shrink-0 text-gold" />
          ) : (
            <CircleAlert size={16} className="mt-0.5 shrink-0 text-ink-3" />
          )}
          <div className="min-w-0 first-letter:uppercase">
            {save.error ? (
              errorText(save.error)
            ) : test.error ? (
              errorText(test.error)
            ) : test.data ? (
              <>
                <div>{test.data.message}</div>
                {test.data.account && (
                  <div className="mt-0.5 text-xs text-ink-3">
                    {[
                      test.data.account.expiresAt ? `Expires ${new Date(test.data.account.expiresAt).toLocaleDateString()}` : null,
                      test.data.account.maxConnections != null ? `${test.data.account.maxConnections} connections` : null,
                      test.data.account.isTrial ? "Trial" : null,
                      test.data.account.formats.length ? `Formats: ${test.data.account.formats.join(", ")}` : null,
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </div>
                )}
              </>
            ) : null}
          </div>
        </div>
      )}
      <button type="submit" hidden />
    </form>
  );
}
