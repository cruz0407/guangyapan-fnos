import { useEffect, useRef, useState } from "react";
import { ApiError } from "../../api/transport";
import { searchFiles } from "./api";
import { isRecord, mergeSearchItems, type FileItem } from "./model";

export interface SearchState {
  active: boolean;
  keyword: string;
  types: number[];
  page: number;
  hasMore: boolean;
  total: number | null;
  items: FileItem[];
  loading: boolean;
  error: string;
  unauthorized: boolean;
}

export const EMPTY_SEARCH: SearchState = {
  active: false,
  keyword: "",
  types: [],
  page: 0,
  hasMore: false,
  total: null,
  items: [],
  loading: false,
  error: "",
  unauthorized: false,
};

const SEARCH_PAGE_SIZE = 50;

function messageOf(error: unknown): string {
  if (error instanceof Error && error.message) return error.message;
  return "网络错误";
}

function isUnauthorizedError(error: unknown): boolean {
  if (!(error instanceof ApiError)) return false;
  if (error.status === 401) return true;
  if (isRecord(error.payload) && error.payload.code === 401) return true;
  return false;
}

export interface FilesSearchOptions {
  onCleared: () => void;
  onNotice: (message: string) => void;
}

export function useFilesSearch({ onCleared, onNotice }: FilesSearchOptions) {
  const [input, setInput] = useState("");
  const inputRef = useRef(input);
  inputRef.current = input;
  const [typeValue, setTypeValue] = useState(0);
  const typeRef = useRef(typeValue);
  typeRef.current = typeValue;
  const [search, setSearch] = useState<SearchState>(EMPTY_SEARCH);
  const searchRef = useRef<SearchState>(EMPTY_SEARCH);
  const seqRef = useRef(0);
  const abortRef = useRef<AbortController | null>(null);
  const debounceRef = useRef<number | null>(null);
  const aliveRef = useRef(true);
  const callbacksRef = useRef({ onCleared, onNotice });
  callbacksRef.current = { onCleared, onNotice };

  function updateSearch(next: SearchState) {
    searchRef.current = next;
    setSearch(next);
  }

  function clearTimers() {
    if (debounceRef.current !== null) {
      window.clearTimeout(debounceRef.current);
      debounceRef.current = null;
    }
  }

  function clearState() {
    clearTimers();
    abortRef.current?.abort();
    abortRef.current = null;
    seqRef.current += 1;
    updateSearch(EMPTY_SEARCH);
  }

  async function run(reset: boolean, keywordOverride?: string) {
    if (!aliveRef.current) return;
    const keyword = (
      keywordOverride ?? (reset ? inputRef.current : searchRef.current.keyword)
    ).trim();
    if (!keyword) {
      clearState();
      return;
    }
    if (!reset && (searchRef.current.loading || !searchRef.current.hasMore))
      return;
    clearTimers();
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    const seq = ++seqRef.current;
    let fileTypes: number[];
    if (reset) {
      fileTypes = typeRef.current > 0 ? [typeRef.current] : [];
    } else {
      fileTypes = searchRef.current.types;
    }
    const requestedPage = reset ? 0 : searchRef.current.page;
    if (reset) {
      updateSearch({
        ...EMPTY_SEARCH,
        active: true,
        keyword,
        types: fileTypes,
        loading: true,
      });
    } else {
      updateSearch({
        ...searchRef.current,
        loading: true,
        error: "",
        unauthorized: false,
      });
    }
    try {
      const data = await searchFiles({
        keyword,
        fileTypes,
        page: requestedPage,
        pageSize: SEARCH_PAGE_SIZE,
        signal: controller.signal,
      });
      if (
        !aliveRef.current ||
        seq !== seqRef.current ||
        controller.signal.aborted
      )
        return;
      const previous = reset ? [] : searchRef.current.items;
      const items = mergeSearchItems(previous, data.items);
      updateSearch({
        active: true,
        keyword,
        types: fileTypes,
        page: requestedPage + 1,
        hasMore: data.hasMore,
        total: data.total,
        items,
        loading: false,
        error: "",
        unauthorized: false,
      });
    } catch (cause) {
      if (
        !aliveRef.current ||
        seq !== seqRef.current ||
        controller.signal.aborted
      )
        return;
      if (cause instanceof DOMException && cause.name === "AbortError") return;
      const unauthorized = isUnauthorizedError(cause);
      const message = unauthorized
        ? "登录状态已失效，请重新登录"
        : messageOf(cause);
      if (reset) {
        updateSearch({
          ...EMPTY_SEARCH,
          active: !unauthorized,
          keyword,
          types: fileTypes,
          loading: false,
          error: message,
          unauthorized,
        });
      } else {
        updateSearch({
          ...searchRef.current,
          loading: false,
          error: message,
        });
        callbacksRef.current.onNotice(`加载更多搜索结果失败: ${message}`);
      }
    } finally {
      if (abortRef.current === controller) abortRef.current = null;
    }
  }

  useEffect(() => {
    if (debounceRef.current !== null) {
      window.clearTimeout(debounceRef.current);
      debounceRef.current = null;
    }
    const keyword = input.trim();
    if (!keyword) {
      const wasSearching =
        searchRef.current.active ||
        searchRef.current.keyword !== "" ||
        searchRef.current.loading ||
        searchRef.current.error !== "" ||
        searchRef.current.unauthorized;
      clearState();
      if (wasSearching) callbacksRef.current.onCleared();
      return;
    }
    debounceRef.current = window.setTimeout(() => {
      debounceRef.current = null;
      void run(true, keyword);
    }, 300);
    return () => {
      if (debounceRef.current !== null) {
        window.clearTimeout(debounceRef.current);
        debounceRef.current = null;
      }
    };
  }, [input]);

  useEffect(
    () => () => {
      aliveRef.current = false;
      clearTimers();
      abortRef.current?.abort();
      abortRef.current = null;
      seqRef.current += 1;
    },
    [],
  );

  function setType(next: number) {
    typeRef.current = next;
    setTypeValue(next);
    const keyword = inputRef.current.trim();
    if (!keyword) return;
    clearTimers();
    void run(true, keyword);
  }

  function loadMore() {
    if (
      !searchRef.current.active ||
      !searchRef.current.hasMore ||
      searchRef.current.loading
    )
      return;
    void run(false);
  }

  function clearSearch() {
    setInput("");
    // If already empty (e.g., search triggered by type only), force reset now.
    if (!input.trim()) {
      const wasSearching =
        searchRef.current.active ||
        searchRef.current.keyword !== "" ||
        searchRef.current.loading ||
        searchRef.current.error !== "" ||
        searchRef.current.unauthorized;
      clearState();
      if (wasSearching) callbacksRef.current.onCleared();
    }
  }

  function resetSilently() {
    clearState();
    setInput("");
  }

  function updateItems(items: FileItem[]) {
    updateSearch({ ...searchRef.current, items });
  }

  return {
    input,
    setInput,
    typeValue,
    setType,
    search,
    searchRef,
    runSearch: run,
    loadMore,
    clearSearch,
    resetSilently,
    updateItems,
  };
}
