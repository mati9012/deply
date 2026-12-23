import type { Settings } from "./api";

const GITHUB = String.raw`(?:(?:https?:\/\/)?(?:www\.)?github\.com\/|git@github\.com:)?`;
const NAME = String.raw`[A-Za-z0-9][A-Za-z0-9\-]{0,38}\/[A-Za-z0-9_.\-]{1,100}`;
const LINK = new RegExp(
  String.raw`^${GITHUB}(${NAME}?)(?:\.git)?(?:\/tree\/([^?#]+))?(?:[\/?#].*)?$`,
);

export const REPOSITORY_PATTERN = String.raw`${GITHUB}${NAME}(?:[\/?#].*)?`;

export function readRepositoryLink<T extends Pick<Settings, "repository" | "branch">>(source: T): T {
  const [, repository, branch] = LINK.exec(source.repository.trim()) ?? [];
  return repository
    ? { ...source, repository, branch: branch?.replace(/\/+$/, "") || source.branch }
    : source;
}
