import { Layers } from "lucide-react";

import type { ItemRef } from "@/bindings/ItemRef";
import type { VariantView } from "@/bindings/VariantView";
import { Select } from "@/ui/Select";
import { useVariants } from "./catalog";

export const AUTO_VERSION = "auto";

/** "FHD · FR · Provider", falling back to the provider's own name for the entry. */
export function versionLabel(v: VariantView): string {
  const parts = [v.quality?.toUpperCase(), v.language?.toUpperCase(), v.source].filter(Boolean);
  return parts.length > 1 ? parts.join(" · ") : v.name;
}

/**
 * Picks which provider version plays. Shown only when an item has more than one;
 * "Best" follows the language and quality preferences in Settings.
 */
export function VersionPicker({
  item,
  count,
  value,
  onChange,
  className,
}: {
  item: ItemRef;
  /** Versions the listing reported (unknown: fetch). The list is fetched only when there may be a choice. */
  count?: number;
  value: string;
  onChange: (value: string) => void;
  /** Width limit where space is shared (a long provider name is cut, shown in full on hover). */
  className?: string;
}) {
  const mayChoose = count === undefined || count > 1;
  const variants = useVariants(item, mayChoose).data ?? [];
  if (!mayChoose || variants.length < 2) return null;
  const options = [
    { value: AUTO_VERSION, label: `Best (${versionLabel(variants[0]!)})` },
    ...variants.map((v) => ({ value: String(v.id), label: versionLabel(v) })),
  ];
  return (
    <Select
      label="Version"
      icon={<Layers />}
      menuLabel={`${variants.length} versions`}
      value={value}
      options={options}
      onChange={onChange}
      className={className}
    />
  );
}

/** The variant id to request, or undefined for the backend's best pick. */
export function chosenVariant(value: string): number | undefined {
  return value === AUTO_VERSION ? undefined : Number(value);
}
