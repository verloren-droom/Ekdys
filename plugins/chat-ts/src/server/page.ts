/** Keep a single page of unique, already validated keys from an unordered record. */
export class FirstPage<K extends string | number, V> {
  private readonly rows: { key: K; value: V }[] = [];
  private more = false;

  constructor(private readonly limit: number) {}

  add(key: K, value: V): void {
    const { rows, limit } = this;
    if (rows.length === limit) {
      this.more = true;
      if (key > rows[limit - 1]!.key) return;
      rows.pop();
    }
    let low = 0, high = rows.length;
    while (low < high) {
      const index = (low + high) >>> 1;
      if (rows[index]!.key < key) low = index + 1;
      else high = index;
    }
    rows.splice(low, 0, { key, value });
  }

  project<T>(render: (key: K, value: V) => T) {
    return {
      entries: this.rows.map(({ key, value }) => render(key, value)),
      nextAfter: this.more ? this.rows.at(-1)!.key : null,
    };
  }
}
