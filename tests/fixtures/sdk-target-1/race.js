// Frozen target 1 game logic. The harness drives the finish and reload events.
const game = window.Infuser;
await game.ready;
const slot = await game.saves.load('race');
export async function finish() {
  const medals = ['win'];
  await game.saves.save('race', {medals}, slot.version);
  return game.achievements.reportEarned(medals, {source:'play'});
}
export function restore() {
  return game.achievements.reportEarned(slot.data.medals, {source:'restore'});
}
