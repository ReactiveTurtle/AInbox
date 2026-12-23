// Mandatory Session.Info shape verified against an isolated OpenCode 2.2.7 host.
export function sessionInfo(id, location, projectID = "project_one", extra = {}) {
  return { id, title: `Session ${id}`, projectID, location: { directory: location.directory,
    ...(location.workspaceID ? { workspaceID: location.workspaceID } : {}) }, cost: 0,
    tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
    time: { created: 1, updated: 1 }, ...extra };
}
