type Fields = Record<string, unknown>;
function record(value: unknown): value is Fields {
  return !!value && typeof value === "object" && !Array.isArray(value);
}

/** Only for read-only collections. Never use for login, config, or write receipts. */
export function collection(
  value: unknown,
  names: string[],
  error: string,
): { rows: unknown[]; fields: Fields } {
  if (Array.isArray(value)) return { rows: value, fields: {} };
  if (!record(value)) throw new Error(error);
  const fields = record(value.data) ? { ...value.data, ...value } : value;
  for (const source of [value, value.data]) {
    if (Array.isArray(source)) return { rows: source, fields };
    if (!record(source)) continue;
    for (const key of names) {
      const rows = source[key];
      if (Array.isArray(rows)) return { rows, fields };
    }
  }
  if (
    names.some((key) => fields[key] != null) ||
    fields.error ||
    fields.success === false
  )
    throw new Error(error);
  return { rows: [], fields };
}

/** A damaged row must not hide its siblings; a wholly corrupt result is not empty. */
export function validRows<T>(
  rows: unknown[],
  parse: (row: unknown) => T | null,
  error: string,
): T[] {
  const items: T[] = [];
  for (const row of rows) {
    const item = parse(row);
    if (item !== null) items.push(item);
  }
  if (rows.length && !items.length) throw new Error(error);
  return items;
}
