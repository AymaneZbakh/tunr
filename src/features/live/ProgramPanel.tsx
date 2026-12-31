// Details beside the inline player: the selected channel's current programme,
// or the one picked in the guide, its actions, and what follows today. Only
// what the guide lists is shown: no guide entry, no programme text.
import { useEffect, useRef, useState } from "react";
import { Bell, BellOff, CircleDot, Heart, History, Link2, Play, RotateCcw, Square } from "lucide-react";

import type { RecordingView } from "@/bindings/RecordingView";
import type { Channel } from "@/features/library/types";
import { AUTO_VERSION, chosenVariant, VersionPicker } from "@/features/library/VersionPicker";
import { playReplay, recordNow, recordProgram, stopRecording, usePlannedRecordings } from "@/features/media/mediaData";
import { formatClock } from "@/lib/format";
import { useSmoothWheel } from "@/lib/smoothScroll";
import { Button, IconButton } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { ChannelLogo } from "@/ui/media";
import { Badge, LiveDot, ProgressBar } from "@/ui/primitives";
import { progressOf, relativeLabel, useProgramDetail, type GuideProgram, type NowNextView } from "./liveData";
import { ShowInfo } from "./ShowInfo";

const dayFmt = new Intl.DateTimeFormat(undefined, { weekday: "short", day: "numeric", month: "short" });
const minute = 60_000;

function timeLeft(p: GuideProgram, now: number): string {
  const m = Math.max(1, Math.round((p.end - now) / minute));
  return m >= 60 ? `${Math.floor(m / 60)} h ${m % 60 ? `${m % 60} min ` : ""}left` : `${m} min left`;
}

export function ProgramPanel({
  channel,
  program,
  guide,
  upcoming,
  now,
  playing,
  favorite,
  onPlay,
  onSelectProgram,
  onToggleFavorite,
  onToggleReminder,
  onMatchGuide,
}: {
  channel: Channel;
  /** A programme picked in the guide; otherwise the channel's now/next is shown. */
  program: GuideProgram | null;
  guide: NowNextView;
  /** The channel's programmes later today (after the one shown). */
  upcoming: GuideProgram[];
  now: number;
  playing: boolean;
  favorite: boolean;
  onPlay: (variant?: number) => void;
  onSelectProgram: (p: GuideProgram) => void;
  onToggleFavorite: () => void;
  onToggleReminder: (p: GuideProgram) => void;
  onMatchGuide: () => void;
}) {
  const [version, setVersion] = useState(AUTO_VERSION);
  useEffect(() => setVersion(AUTO_VERSION), [channel.id]);
  const scroll = useRef<HTMLDivElement>(null);
  useSmoothWheel(scroll, "y");

  const focus = program ?? guide.now;
  const detail = useProgramDetail(channel.ref?.channelId ?? null, focus?.id ?? null).data;
  const description = detail?.description ?? focus?.description ?? null;
  const airing = !!focus && focus.start <= now && focus.end > now;
  const future = !!focus && focus.start > now;
  const past = !!focus && focus.end <= now;
  const hasGuide = !!channel.ref?.epgId || channel.programs.length > 0;
  const later = upcoming.filter((p) => p.start >= Math.max(now, focus?.end ?? now) && p.start !== focus?.start);
  const list = later.length > 0 ? later : !program && guide.next ? [guide.next] : [];

  // Recordings of this channel from the programme shown to the end of the list.
  const channelId = channel.ref?.channelId ?? null;
  const from = Math.floor(Math.min(focus?.start ?? now, now) / minute) * minute;
  const to = Math.ceil((Math.max(focus?.end ?? now, list[list.length - 1]?.end ?? now, now) + 1) / minute) * minute;
  const planned = usePlannedRecordings(channelId != null ? [channelId] : [], from, to).data ?? [];
  const recordingOf = (p: GuideProgram | null): RecordingView | undefined =>
    planned.find((r) => (p?.id != null && r.programId === p.id) || (r.state === "recording" && (!p || (p.start <= now && p.end > now))));
  const covering = recordingOf(focus ?? null);
  const [busy, setBusy] = useState(false);
  const act = async (run: () => Promise<unknown>) => {
    setBusy(true);
    await run();
    setBusy(false);
  };

  return (
    <section aria-label="Programme details" className="@container flex min-h-0 min-w-0 flex-1 flex-col">
      <div className="flex items-center gap-3 @max-[320px]:gap-1">
        <span className="@max-[320px]:hidden">
          <ChannelLogo name={channel.name} url={channel.logoUrl} size={40} />
        </span>
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-base font-semibold" title={channel.name}>
            {channel.name}
          </h2>
          <div className="truncate text-2xs text-ink-4">
            {channel.number ? `Ch ${channel.number} · ` : ""}
            {channel.categoryId || "Uncategorised"}
          </div>
        </div>
        {channel.ref && channel.ref.variants > 1 && (
          <VersionPicker
            item={{ kind: "channel", id: channel.ref.channelId }}
            count={channel.ref.variants}
            value={version}
            onChange={(v) => {
              setVersion(v);
              // While the channel plays there is no Watch button: switch straight away.
              if (playing) onPlay(chosenVariant(v));
            }}
            className="max-w-[min(220px,40%)] shrink @max-[320px]:hidden"
          />
        )}
        {channel.ref && (
          <IconButton label="Match guide" onClick={onMatchGuide} className="@max-[320px]:hidden">
            <Link2 size={15} />
          </IconButton>
        )}
        <IconButton label={favorite ? "Remove from favorites" : "Add to favorites"} active={favorite} onClick={onToggleFavorite} className={favorite ? "!text-gold" : ""}>
          <Heart size={16} fill={favorite ? "currentColor" : "none"} />
        </IconButton>
      </div>

      <div ref={scroll} className="mt-3 min-h-0 flex-1 overflow-y-auto pr-1 @max-[320px]:mt-1.5">
        {focus ? (
          <div>
            <div className={cn("flex items-center gap-2 text-2xs font-bold tracking-[0.12em] uppercase", airing ? "text-gold" : "text-ink-4")}>
              {airing && <LiveDot />}
              {airing ? (playing ? "Now playing" : "On now") : future ? "Later" : "Earlier"}
            </div>
            <div className="mt-1 text-xl leading-snug font-semibold @max-[320px]:line-clamp-2 @max-[320px]:text-sm">{focus.title}</div>
            <div className="mt-1 flex items-center gap-3 text-xs text-ink-3 tabular-nums">
              <span>
                {program && !airing ? `${dayFmt.format(focus.start)} · ` : ""}
                {formatClock(focus.start)} – {formatClock(focus.end)}
              </span>
              <span className={cn("ml-auto font-semibold", airing ? "text-gold" : "text-ink-4")}>{airing ? timeLeft(focus, now) : relativeLabel(focus, now)}</span>
            </div>
            {airing && <ProgressBar value={progressOf(focus, now)} className="mt-2" />}
            <div className="mt-2 flex flex-wrap items-center gap-1.5">
              {(detail?.episode ?? focus.episode) && <Badge tone="outline">{detail?.episode ?? focus.episode}</Badge>}
              {(detail?.category ?? focus.category) && <Badge tone="outline">{detail?.category ?? focus.category}</Badge>}
              {focus.catchup && (
                <Badge tone="outline" className="gap-1">
                  <History size={10} /> Catch-up
                </Badge>
              )}
              {focus.reminder && (
                <Badge tone="gold" className="gap-1">
                  <Bell size={10} /> Reminder set
                </Badge>
              )}
            </div>
            {description && <p className="mt-2 max-w-[90ch] text-sm leading-relaxed text-ink-2">{description}</p>}
            {detail?.guide && <p className="mt-1.5 text-2xs text-ink-4">Guide: {detail.guide}</p>}
            <ShowInfo key={focus.title} title={focus.title} />
          </div>
        ) : (
          <p className="text-sm text-ink-4">
            {hasGuide ? "The guide lists no programme for this channel right now." : "This channel has no guide entry. You can match it to one from your guides."}
          </p>
        )}

        <div className="mt-3 flex flex-wrap items-center gap-2 @max-[320px]:sticky @max-[320px]:bottom-0 @max-[320px]:mt-2 @max-[320px]:gap-1 @max-[320px]:bg-surface @max-[320px]:pt-1 @max-[320px]:[&_button]:h-7 @max-[320px]:[&_button]:px-2.5 @max-[320px]:[&_button]:text-xs @max-[320px]:[&_button_svg]:hidden">
          {!(playing && airing) && (
            <Button variant="primary" icon={<Play size={14} fill="currentColor" />} onClick={() => onPlay(chosenVariant(version))}>
              {program && !airing ? "Watch live" : "Watch"}
            </Button>
          )}
          {channelId != null && past && focus?.catchup && focus.id !== undefined && (
            <Button icon={<RotateCcw size={14} />} onClick={() => void playReplay(channelId, focus.id as number, focus.title)}>
              Replay
            </Button>
          )}
          {channelId != null &&
            !past &&
            (covering ? (
              <Button
                icon={covering.state === "recording" ? <Square size={12} fill="currentColor" /> : <CircleDot size={14} />}
                disabled={busy}
                onClick={() => void act(() => stopRecording(covering))}
                className="!text-gold"
              >
                {covering.state === "recording" ? "Stop recording" : "Cancel recording"}
              </Button>
            ) : (
              <Button
                icon={<CircleDot size={14} className="text-gold" />}
                disabled={busy}
                onClick={() => void act(() => (focus?.id !== undefined ? recordProgram(channelId, focus.id) : recordNow(channelId, channel.name)))}
                title={focus?.id !== undefined ? "Record this programme" : "Record this channel now"}
              >
                {focus?.id !== undefined ? "Record" : "Record now"}
              </Button>
            ))}
          {future && focus?.id !== undefined && (
            <Button icon={focus.reminder ? <BellOff size={14} /> : <Bell size={14} />} onClick={() => onToggleReminder(focus)}>
              {focus.reminder ? "Cancel reminder" : "Remind me"}
            </Button>
          )}
        </div>

        {list.length > 0 && (
          <div className="mt-4 border-t border-line pt-3">
            <div className="mb-1 text-2xs font-bold tracking-[0.12em] text-ink-4 uppercase">Coming up today</div>
            <ul aria-label="Coming up today">
              {list.map((p) => {
                const rec = recordingOf(p);
                return (
                  <li key={p.start} className="group flex items-center gap-3 rounded-md px-2 py-1.5 hover:bg-surface-2">
                    <button type="button" onClick={() => onSelectProgram(p)} className="focus-ring flex min-w-0 flex-1 items-baseline gap-3 rounded-sm text-left">
                      <span className="w-16 shrink-0 text-xs text-ink-3 tabular-nums">{formatClock(p.start)}</span>
                      <span className="min-w-0 truncate text-sm font-medium text-ink">{p.title}</span>
                    </button>
                    {p.id !== undefined && channel.ref && (
                      <IconButton
                        size="sm"
                        label={p.reminder ? `Cancel reminder for ${p.title}` : `Remind me of ${p.title}`}
                        active={p.reminder}
                        className={p.reminder ? "!text-gold" : "opacity-60 group-hover:opacity-100"}
                        onClick={() => onToggleReminder(p)}
                      >
                        {p.reminder ? <Bell size={13} fill="currentColor" /> : <Bell size={13} />}
                      </IconButton>
                    )}
                    {p.id !== undefined && channelId != null && (
                      <IconButton
                        size="sm"
                        label={rec ? `Cancel recording of ${p.title}` : `Record ${p.title}`}
                        active={!!rec}
                        className={rec ? "!text-gold" : "opacity-60 group-hover:opacity-100"}
                        onClick={() => void (rec ? stopRecording(rec) : recordProgram(channelId, p.id as number))}
                      >
                        <CircleDot size={13} fill={rec ? "currentColor" : "none"} />
                      </IconButton>
                    )}
                  </li>
                );
              })}
            </ul>
          </div>
        )}
      </div>
    </section>
  );
}
