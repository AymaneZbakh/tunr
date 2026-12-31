import { createContext, useContext } from "react";

/** The main content scroll container, for virtualized lists that scroll with the page. */
export const ScrollContext = createContext<HTMLElement | null>(null);

export function useScrollElement(): HTMLElement | null {
  return useContext(ScrollContext);
}
