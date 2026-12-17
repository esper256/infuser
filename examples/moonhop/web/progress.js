// A crossing unlocks the next lake. Only that monotonic number persists.
// A stale tab may safely keep the higher unlock from another device.
export function progress(sdk) {
  let version;
  let cleared = 0;
  let pending = 0;

  async function load() {
    version = undefined;
    const slot = await sdk.saves.load('journey');
    const data = slot.version === 0 ? {schema: 1, cleared: 0} : slot.data;
    if (data?.schema !== 1 || !Number.isSafeInteger(data.cleared) || data.cleared < 0) {
      throw new DOMException('Incompatible save. Return to the Library and check for an update.', 'DataError');
    }
    version = slot.version;
    cleared = data.cleared;
    if (cleared) void sdk.achievements.reportEarned(['first_crossing'], {source: 'restore'});
    if (pending > cleared) return unlock(pending);
    pending = 0;
    return cleared;
  }

  async function unlock(level) {
    if (version === undefined) throw Error('Load first.');
    if (level <= cleared) return cleared;
    pending = level;
    sdk.saves.setDirty(true);
    const expected = version;
    version = undefined;
    const result = await sdk.saves.save('journey', {schema: 1, cleared: level}, expected);
    version = result.version;
    cleared = level;
    pending = 0;
    void sdk.achievements.reportEarned(['first_crossing']);
    return cleared;
  }

  return {
    async recover() {
      // Even a lost reply may have committed. Read before trying again.
      const level = await load();
      sdk.saves.setDirty(false);
      return level;
    },
    async finish(level) {
      const result = await unlock(level);
      sdk.saves.setDirty(false);
      return result;
    },
    get confirmed() { return version !== undefined && pending <= cleared; }
  };
}
