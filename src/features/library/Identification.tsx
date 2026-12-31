// How a movie or series was identified, shown on its page: which external
// record it was matched to, on what evidence and with what confidence, and
// the user's controls to confirm, reject, look up again or correct the title.
// A rating appears only from a verified match, always with its source.
import { useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { Check, ExternalLink, PencilLine, RefreshCw, ScanSearch, Star, X } from "lucide-react";

import type { MatchView } from "@/bindings/MatchView";
import type { MetadataView } from "@/bindings/MetadataView";
import type { MetaTarget } from "@/bindings/MetaTarget";
import type { SourcedRating } from "@/bindings/SourcedRating";
import { openSourcePage, useCorrection, type Correction } from "@/features/discover/metadata";
import { useNav } from "@/app/navStore";
import { isTauri } from "@/lib/ipc";
import { queryKeys } from "@/lib/queryClient";
import { loadSettings } from "@/lib/settings";
import { Button } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { Badge } from "@/ui/primitives";
import { Section } from "@/ui/Section";

const INPUT =
  "focus-ring h-control w-full min-w-0 rounded-md border border-line bg-[rgb(var(--rgb-bg)/0.5)] px-3 text-sm placeholder:text-ink-4 hover:border-line-2 focus:border-gold-line";

export function formatRating(r: SourcedRating): string {
  return r.scale === 10 ? r.value.toFixed(1) : `${r.value.toFixed(1)}/${r.scale}`;
}

/** "★ 9.3 TVmaze": the value with the source it comes from, linked. */
export function RatingLine({ rating }: { rating: SourcedRating }) {
  return (
    <span className="inline-flex items-center gap-1 text-ink-2">
      <Star size={13} className="text-gold" fill="currentColor" aria-hidden />
      <span className="tabular-nums">{formatRating(rating)}</span>
      <SourceLink url={rating.url} className="text-ink-4">
        {rating.source}
      </SourceLink>
    </span>
  );
}

function SourceLink({ url, children, className }: { url: string | null; children: React.ReactNode; className?: string }) {
  if (!url) return <span className={className}>{children}</span>;
  return (
    <button
      type="button"
      onClick={() => openSourcePage(url)}
      title={url}
      className={cn("focus-ring inline-flex items-center gap-1 rounded-xs underline-offset-2 hover:text-gold hover:underline", className)}
    >
      {children}
      <ExternalLink size={11} aria-hidden />
    </button>
  );
}

function percent(c: number): string {
  return `${Math.round(c * 100)}%`;
}

function MatchRow({ m, suggestion, busy, onAct }: { m: MatchView; suggestion: boolean; busy: boolean; onAct: (c: Correction) => void }) {
  const confirmed = m.status === "confirmed";
  return (
    <li className="flex flex-wrap items-start justify-between gap-x-6 gap-y-3 py-3.5 first:pt-0 last:pb-0">
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-sm font-semibold">{m.name}</span>
          {suggestion ? (
            <Badge tone="outline">Possible match · not used</Badge>
          ) : confirmed ? (
            <Badge tone="gold">Confirmed by you</Badge>
          ) : (
            <Badge>Matched automatically</Badge>
          )}
        </div>
        <div className="mt-1 text-sm text-ink-2">
          {m.title}
          {m.year != null && <span className="text-ink-3"> ({m.year})</span>}
        </div>
        <div className="mt-1 text-xs text-ink-3">
          {confirmed ? "You confirmed this record." : `Based on ${m.evidence.length ? m.evidence.join(", ") : "the title"} · confidence ${percent(m.confidence)}`}
        </div>
        <div className="mt-1 flex flex-wrap items-center gap-x-3 text-2xs text-ink-4">
          <SourceLink url={m.url}>View on {m.name}</SourceLink>
          <span>
            {m.attribution ?? m.name}
            {m.license && ` · ${m.license}`}
          </span>
        </div>
      </div>
      <div className="flex shrink-0 gap-2">
        {!confirmed && (
          <Button size="sm" icon={<Check size={13} />} disabled={busy} onClick={() => onAct({ action: "confirm", service: m.service })}>
            {suggestion ? "It’s this title" : "Confirm"}
          </Button>
        )}
        <Button size="sm" variant="ghost" icon={<X size={13} />} disabled={busy} onClick={() => onAct({ action: "reject", service: m.service })}>
          Not this title
        </Button>
      </div>
    </li>
  );
}

function CorrectForm({
  title,
  year,
  busy,
  onSave,
  onCancel,
}: {
  title: string;
  year: number | null;
  busy: boolean;
  onSave: (title: string | null, year: number | null) => void;
  onCancel: () => void;
}) {
  const [t, setT] = useState(title);
  const [y, setY] = useState(year != null ? String(year) : "");
  const yearNum = y.trim() ? Number(y) : null;
  const yearOk = yearNum === null || (Number.isInteger(yearNum) && yearNum >= 1870 && yearNum <= 2200);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!yearOk) return;
    onSave(t.trim() || null, yearNum);
  };
  return (
    <form onSubmit={submit} className="mt-4 flex flex-wrap items-end gap-3 border-t border-line pt-4">
      <label className="flex min-w-[16rem] flex-1 flex-col gap-1 text-xs text-ink-3">
        Title
        <input className={INPUT} value={t} maxLength={300} onChange={(e) => setT(e.target.value)} autoFocus />
      </label>
      <label className="flex w-28 flex-col gap-1 text-xs text-ink-3">
        Year
        <input className={cn(INPUT, !yearOk && "border-[rgb(220_90_80/0.7)]")} value={y} inputMode="numeric" maxLength={4} placeholder="—" onChange={(e) => setY(e.target.value.replace(/\D/g, ""))} />
      </label>
      <div className="flex gap-2">
        <Button type="submit" variant="primary" size="md" disabled={busy || !yearOk}>
          Save and look up
        </Button>
        <Button variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
      </div>
      <p className="basis-full text-2xs text-ink-4">
        Changes the title shown in TUNR and the one used for identification. Your sources’ listings are left as they are.
      </p>
    </form>
  );
}

/**
 * The identification panel. `title`/`year` are what the item shows now
 * (the user's correction, if any, or the cleaned listing title).
 */
export function IdentificationPanel({ target, metadata, title, year }: { target: MetaTarget; metadata: MetadataView; title: string; year: number | null }) {
  const correction = useCorrection(target);
  const [editing, setEditing] = useState(false);
  const openSettings = useNav((s) => s.openSettings);
  const settings = useQuery({ queryKey: queryKeys.settings, queryFn: loadSettings, enabled: isTauri() });
  const online = settings.data?.onlineMetadata ?? false;
  const busy = correction.isPending;
  const act = (c: Correction) => correction.mutate(c);
  const corrected = metadata.correctedTitle != null || metadata.correctedYear != null;
  const nothing = metadata.matches.length === 0 && !metadata.suggestion;

  return (
    <Section title="Identification" subtitle="How this title was matched to external catalogues">
      <div className="panel rounded-xl p-5">
        {nothing ? (
          <div className="flex items-start gap-3 text-sm">
            <ScanSearch size={18} className="mt-0.5 shrink-0 text-ink-4" aria-hidden />
            <div>
              <p className="text-ink-2">Not identified. Everything on this page comes from your sources’ listings.</p>
              {!online && (
                <p className="mt-1 text-xs text-ink-3">
                  Online identification is off.{" "}
                  <button type="button" className="focus-ring rounded-xs text-gold hover:underline" onClick={() => openSettings("metadata")}>
                    Turn it on in Settings
                  </button>{" "}
                  to look titles up in TVmaze and Wikidata.
                </p>
              )}
            </div>
          </div>
        ) : (
          <ul className="divide-y divide-line">
            {metadata.matches.map((m) => (
              <MatchRow key={m.service} m={m} suggestion={false} busy={busy} onAct={act} />
            ))}
            {metadata.suggestion && <MatchRow m={metadata.suggestion} suggestion busy={busy} onAct={act} />}
          </ul>
        )}

        {corrected && !editing && (
          <p className="mt-4 border-t border-line pt-3 text-xs text-ink-3">
            You corrected this title to <span className="text-ink-2">“{metadata.correctedTitle ?? title}”</span>
            {metadata.correctedYear != null && ` (${metadata.correctedYear})`}.{" "}
            <button type="button" className="focus-ring rounded-xs text-ink-2 hover:text-gold hover:underline" disabled={busy} onClick={() => act({ action: "correct", title: null, year: null })}>
              Undo correction
            </button>
          </p>
        )}

        {editing ? (
          <CorrectForm
            title={title}
            year={year}
            busy={busy}
            onCancel={() => setEditing(false)}
            onSave={(t, y) => {
              act({ action: "correct", title: t, year: y });
              setEditing(false);
            }}
          />
        ) : (
          <div className="mt-4 flex flex-wrap gap-2 border-t border-line pt-4">
            <Button size="sm" icon={<PencilLine size={13} />} onClick={() => setEditing(true)} disabled={busy}>
              Correct title &amp; year
            </Button>
            <Button size="sm" variant="ghost" icon={<RefreshCw size={13} />} onClick={() => act({ action: "lookup" })} disabled={busy || !online}>
              Look up again
            </Button>
          </div>
        )}
        {correction.isError && <p className="mt-2 text-xs text-danger">That change could not be saved.</p>}
      </div>
    </Section>
  );
}
