import { QueryClient } from "@tanstack/react-query";
export function createClient() {
  return new QueryClient({
    defaultOptions: {
      queries: {
        retry: false,
        refetchOnWindowFocus: false,
        refetchOnReconnect: false,
        networkMode: "always",
        staleTime: Infinity,
      },
      mutations: { retry: false, networkMode: "always" },
    },
  });
}
