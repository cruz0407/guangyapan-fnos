import { createContext, useContext } from "react";
import type { StrmPayload } from "./model";

export interface StrmPollOwnerState {
  data?: StrmPayload;
  error?: Error | null;
  /** Group-triggered refresh; resolves after the new poll run ends. */
  refetch: () => Promise<void>;
  refresh: () => void;
}

/**
 * Supplied by the shell-level unique 1500 ms STRM owner. When absent (unit
 * tests or standalone rendering) the page owns its own grouped poller.
 */
export const StrmPollOwnerContext = createContext<StrmPollOwnerState | null>(
  null,
);

export function useStrmPollOwner(): StrmPollOwnerState | null {
  return useContext(StrmPollOwnerContext);
}
