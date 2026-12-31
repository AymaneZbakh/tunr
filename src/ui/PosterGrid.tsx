import { memo, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";

import { useScrollElement } from "@/app/scroll";

const MIN_CARD = 150;
const GAP_X = 18;
const GAP_Y = 22;
const META_HEIGHT = 46;

interface RowProps<T> {
  items: readonly T[];
  start: number;
  columns: number;
  cardWidth: number;
  renderItem: (item: T, width: number) => ReactNode;
}

function RowCellsImpl<T>({ items, start, columns, cardWidth, renderItem }: RowProps<T>) {
  return <>{items.slice(start, start + columns).map((item) => renderItem(item, cardWidth))}</>;
}

/** Cells only re-render when their data changes, not on every scroll frame. */
const RowCells = memo(RowCellsImpl) as typeof RowCellsImpl;

/**
 * Responsive poster grid virtualized by row against the page scroller, so
 * libraries with thousands of titles render only what is on screen.
 */
export function PosterGrid<T>({
  items,
  label,
  renderItem,
  onEndReached,
  onVisible,
}: {
  items: readonly T[];
  label: string;
  renderItem: (item: T, width: number) => ReactNode;
  /** Called when the last rendered row nears the end of `items` (load the next page). */
  onEndReached?: () => void;
  /** Called with the items in the rendered rows when they change (identify what is on screen first). */
  onVisible?: (items: readonly T[]) => void;
}) {
  const scroller = useScrollElement();
  const host = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  const [offset, setOffset] = useState(0);

  useLayoutEffect(() => {
    const el = host.current;
    if (!el) return;
    const measure = () => {
      // Hidden behind a details page (display: none): keep the last layout,
      // so coming back shows the same rows without a reflow.
      if (el.clientWidth === 0) return;
      setWidth(el.clientWidth);
      setOffset(el.offsetTop);
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const columns = Math.max(2, Math.floor((width + GAP_X) / (MIN_CARD + GAP_X)));
  const cardWidth = width > 0 ? (width - GAP_X * (columns - 1)) / columns : MIN_CARD;
  const rowHeight = cardWidth * 1.5 + META_HEIGHT + GAP_Y;
  const rows = Math.ceil(items.length / columns);

  const virtual = useVirtualizer({
    count: rows,
    getScrollElement: () => scroller,
    estimateSize: () => rowHeight,
    overscan: 4,
    scrollMargin: offset,
    // Render scroll updates in the normal React cycle instead of synchronously
    // inside the scroll event, which keeps eased scrolling at full frame rate.
    useFlushSync: false,
    // Re-render only when the rendered rows change, not on every scroll frame:
    // a row's position depends on its index alone, so nothing else moves. No
    // container or row refs are registered, so positions stay in React (`top`).
    directDomUpdates: true,
  });

  // Row sizes are estimates: re-measure (and re-render, which a same-range
  // measure would not trigger) when the card size changes.
  const measured = useRef(rowHeight);
  const [, remeasured] = useState(0);
  useLayoutEffect(() => {
    if (measured.current === rowHeight) return;
    measured.current = rowHeight;
    virtual.measure();
    remeasured((n) => n + 1);
  }, [rowHeight, virtual]);

  const rendered = virtual.getVirtualItems();
  const lastRow = rendered[rendered.length - 1]?.index ?? 0;
  useEffect(() => {
    if (onEndReached && lastRow >= rows - 3) onEndReached();
  }, [lastRow, rows, onEndReached]);
  const firstRow = rendered[0]?.index ?? 0;
  // Reported once scrolling settles, never on scroll frames.
  useEffect(() => {
    if (!onVisible || width === 0) return;
    const t = setTimeout(() => onVisible(items.slice(firstRow * columns, (lastRow + 1) * columns)), 300);
    return () => clearTimeout(t);
  }, [onVisible, items, firstRow, lastRow, columns, width]);

  return (
    <div ref={host} role="list" aria-label={label} className="relative w-full" style={{ height: virtual.getTotalSize() }}>
      {width > 0 &&
        rendered.map((row) => (
          <div
            key={row.key}
            className="absolute inset-x-0 grid"
            style={{
              top: row.start - offset,
              gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))`,
              columnGap: GAP_X,
            }}
          >
            <RowCells items={items} start={row.index * columns} columns={columns} cardWidth={cardWidth} renderItem={renderItem} />
          </div>
        ))}
    </div>
  );
}
