// Display only. Never fetch icon URLs, read files or derive an action address.
import { basename, isAbsolute } from "node:path";
const line = (value, max) => typeof value === "string" && value.isWellFormed() && value.trim().length > 0 &&
  [...value].length <= max && !/\p{Cc}/u.test(value);
export function validProjectContext(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value) &&
    Object.keys(value).every(key => ["title", "iconText"].includes(key)) && line(value.title, 240) &&
    (!Object.hasOwn(value, "iconText") || line(value.iconText, 16));
}
function textIcon(value) {
  return line(value, 16) && /^(?:\p{Extended_Pictographic}|\p{Regional_Indicator})[\p{Extended_Pictographic}\p{Emoji_Component}\u200d\ufe0f]*$/u.test(value);
}
export function projectContextFor(project) {
  const folder = typeof project?.canonical === "string" && isAbsolute(project.canonical)
    ? basename(project.canonical.replaceAll("\\", "/")) : undefined;
  const title = line(project?.name, 240) ? project.name : folder;
  if (!line(title, 240)) return undefined;
  const icon = [project?.icon?.override, project?.icon?.url].find(textIcon);
  return { title, iconText: icon ?? "📁" };
}
