// Keep writes locked until a compatible head is confirmed. An interrupted
// response may mean the exact write already committed.
export function checkpoint(cloud, group, valid) {
  let head, pending, busy = false;
  async function load() {
    head = undefined;
    const snapshot = await cloud.load(group);
    if (!valid(snapshot.files)) throw Error('This save needs another game version.');
    const candidateRevision = snapshot.conflicts?.[0]?.candidate_revision;
    if (candidateRevision) {
      const other = await cloud.read(group,candidateRevision);
      if (!valid(other.files)) throw Error('Another version is needed to compare these saves.');
      return {choices:[snapshot.files,other.files],candidateRevision,revision:snapshot.revision};
    }
    head = snapshot;
    return {files:head.files};
  }
  async function run(work) {
    if (busy) throw Error('A checkpoint is in progress.');
    busy = true;
    try { return await work(); } finally { busy = false; }
  }
  async function send() {
    try {
      const result = pending.candidateRevision ? await cloud.resolve(group,pending) : await cloud.commit(group,pending);
      if (!['saved','conflict'].includes(result.status)) throw Error('Save not confirmed.');
    } catch (error) {
      // Another device made the choice. Never replay the losing copy as a
      // new write. Uncertain requests still retain their exact ID and body.
      if (!pending.candidateRevision || error.code !== 'conflict_already_resolved') throw error;
    }
    pending = undefined;
    return load();
  }
  let conflict;
  async function refresh(work) {
    const state = await run(work);
    conflict = state.choices ? state : null;
    return state;
  }
  function save(files, choice) {
    return refresh(async () => {
      if (pending || (!head && !choice) || !valid(files)) throw Error('Load or retry the existing save first.');
      pending = {expectedRevision:(choice || head).revision, commitId:crypto.randomUUID(),
        files:structuredClone(files),candidateRevision:choice?.candidateRevision};
      head = undefined;
      return send();
    });
  }
  return {
    retry:()=>refresh(pending ? send : load),
    save:files=>save(files),
    choose:index=>save(conflict?.choices[index],conflict),
    get confirmed(){ return !busy && !!head && !pending; }
  };
}
