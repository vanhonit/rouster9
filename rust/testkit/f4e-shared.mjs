export const scenario = { refreshSteps: [], copilotSteps: [] };
export const rows = [];
export function reset(value) {
  scenario.refreshSteps = [...(value.refreshSteps || [])];
  scenario.copilotSteps = [...(value.copilotSteps || [])];
  rows.length = 0;
}
export function refreshRow(fn, args) { rows.push({ ev: "refresh-loader", fn, args }); }
