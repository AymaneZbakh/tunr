// Settings › Metadata: whether titles may be looked up online, and every
// metadata source with its licence and whether it is in use.
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

import type { AppSettings } from "@/bindings/AppSettings";
import type { SourceInfo } from "@/bindings/SourceInfo";
import { metadataSourcesKey, openSourcePage, useMetadataSources } from "@/features/discover/metadata";
import { call, IpcCallError } from "@/lib/ipc";
import { queryKeys } from "@/lib/queryClient";
import { loadSettings } from "@/lib/settings";
import { Button } from "@/ui/Button";
import { Badge, FieldRow, Switch } from "@/ui/primitives";
import { SettingsGroup } from "./SettingsPage";

const COMMERCIAL: Record<SourceInfo["commercial"], string> = {
  allowed: "Commercial use allowed",
  requiresLicense: "Needs a commercial licence",
  local: "Local data",
};

function SourceRow({ s }: { s: SourceInfo }) {
  const active = !s.unavailable;
  return (
    <FieldRow label={s.name} description={s.unavailable ?? (s.commercial === "local" ? s.license : s.attribution) ?? ""}>
      <div className="flex flex-col items-end gap-1 text-right">
        <div className="flex flex-wrap justify-end gap-1.5">
          {s.license && s.commercial !== "local" && <Badge tone="outline">{s.license}</Badge>}
          <Badge tone={active ? "gold" : "neutral"}>{active ? "In use" : "Not in use"}</Badge>
        </div>
        <span className="text-2xs text-ink-4">
          {COMMERCIAL[s.commercial]}
          {s.kinds.length > 0 && ` · ${s.kinds.map((k) => (k === "movie" ? "movies" : "series")).join(", ")}`}
          {s.homepage && (
            <>
              {" · "}
              <button type="button" className="focus-ring rounded-xs hover:text-gold hover:underline" onClick={() => openSourcePage(s.homepage ?? "")}>
                Website
              </button>
            </>
          )}
        </span>
      </div>
    </FieldRow>
  );
}

const TMDB_KEYS = "https://www.themoviedb.org/settings/api";
const KEY_INPUT =
  "focus-ring h-control w-72 min-w-0 rounded-md border border-line bg-[rgb(var(--rgb-bg)/0.5)] px-3 text-sm placeholder:text-ink-4 hover:border-line-2 focus:border-gold-line";
const errorText = (e: unknown) => (e instanceof IpcCallError ? e.message : e instanceof Error ? e.message : String(e)).replace(/^invalid input: /, "");

/** The user's own TMDB API key: added (checked with TMDB first), or removed. Never shown back. */
function TmdbKey() {
  const qc = useQueryClient();
  const [key, setKey] = useState("");
  const configured = useQuery({ queryKey: ["metadata", "tmdb"], queryFn: () => call("metadata_tmdb_configured") });
  const done = () => {
    setKey("");
    void qc.invalidateQueries({ queryKey: ["metadata", "tmdb"] });
    void qc.invalidateQueries({ queryKey: metadataSourcesKey });
  };
  const add = useMutation({ mutationFn: () => call("metadata_tmdb_set_key", { key }), onSuccess: done });
  const remove = useMutation({ mutationFn: () => call("metadata_tmdb_remove_key"), onSuccess: done });
  const error = add.error ?? remove.error;
  return (
    <SettingsGroup
      title="TMDB"
      description="Ratings, posters, synopses and genres for movies as well as series, from The Movie Database. It uses your own free TMDB API key, under TMDB’s terms; titles are then also sent to TMDB."
    >
      {configured.data ? (
        <FieldRow label="Your TMDB key" description="In use. It is kept in Windows’ credential store and never shown again.">
          <Button variant="secondary" size="sm" disabled={remove.isPending} onClick={() => remove.mutate()}>
            Remove key
          </Button>
        </FieldRow>
      ) : (
        <FieldRow label="Your TMDB key" description="Paste an API key or read access token from your TMDB account settings.">
          <form
            className="flex items-center gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              if (key.trim()) add.mutate();
            }}
          >
            <input
              className={KEY_INPUT}
              type="password"
              autoComplete="off"
              spellCheck={false}
              aria-label="TMDB API key"
              placeholder="API key"
              value={key}
              onChange={(e) => setKey(e.target.value)}
            />
            <Button type="submit" variant="primary" size="sm" disabled={!key.trim() || add.isPending}>
              {add.isPending ? "Checking…" : "Save"}
            </Button>
          </form>
        </FieldRow>
      )}
      {error && (
        <p role="alert" className="pb-3 text-sm text-ink-2">
          {errorText(error)}
        </p>
      )}
      <p className="pb-2 text-xs text-ink-4">
        No key yet?{" "}
        <button type="button" className="focus-ring rounded-xs text-ink-3 hover:text-gold hover:underline" onClick={() => openSourcePage(TMDB_KEYS)}>
          Get one free at themoviedb.org
        </button>
        . This product uses the TMDB API but is not endorsed or certified by TMDB.
      </p>
    </SettingsGroup>
  );
}

export function MetadataSettings() {
  const qc = useQueryClient();
  const settings = useQuery({ queryKey: queryKeys.settings, queryFn: loadSettings, refetchOnMount: "always" });
  const sources = useMetadataSources();

  const save = useMutation({
    mutationFn: (patch: Partial<AppSettings>) => {
      return call("settings_update", { changes: patch });
    },
    onSuccess: (saved) => {
      qc.setQueryData(queryKeys.settings, saved);
      void qc.invalidateQueries({ queryKey: metadataSourcesKey });
    },
  });

  if (!settings.data) {
    return <p className="text-sm text-ink-3">{settings.error ? `Could not load settings: ${String(settings.error)}` : "Loading settings…"}</p>;
  }
  const s = settings.data;

  return (
    <div className="flex flex-col gap-8">
      <SettingsGroup
        title="Identification"
        description="TUNR cleans up your sources’ titles on this device. Online identification also looks them up in public catalogues to add posters, synopses, genres and ratings, and only shows what it matched with confidence."
      >
        <FieldRow
          label="Look titles up online"
          description="Sends movie and series titles (and years) from your library to TVmaze and Wikidata (and TMDB, with your key), and a guide programme's title to TVmaze when you ask about it. Nothing else is sent: no account, address or viewing history."
        >
          <Switch label="Look titles up online" checked={s.onlineMetadata} onChange={(v) => save.mutate({ onlineMetadata: v })} />
        </FieldRow>
        {save.isError && (
          <p role="alert" className="pb-3 text-sm text-ink-2">
            Could not save: {String(save.error)}
          </p>
        )}
      </SettingsGroup>

      <TmdbKey />

      <SettingsGroup
        title="Sources"
        description="Where each piece of information can come from. Ratings are shown only from a licensed source and a verified match; nothing is estimated or made up."
      >
        {sources.data?.map((src) => <SourceRow key={src.id} s={src} />)}
        {sources.isPending && <p className="py-3 text-sm text-ink-3">Loading…</p>}
      </SettingsGroup>
    </div>
  );
}
