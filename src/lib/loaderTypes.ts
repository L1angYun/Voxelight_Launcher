export type Loader = "vanilla" | "fabric" | "quilt" | "forge" | "neoforge" | "optifine";

export interface LoaderVersion {
  id: string;
  stable: boolean;
  recommended?: boolean;
  /** False for a build the launcher cannot install, such as one its publisher made no installer for. */
  supported?: boolean;
}

/** The version a picker starts with: recommended, else stable, else the newest the launcher can install. */
export function defaultLoaderVersion(versions: LoaderVersion[]) {
  const installable = versions.filter(version => version.supported !== false);
  return (installable.find(version => version.recommended) ?? installable.find(version => version.stable) ?? installable[0])?.id ?? "";
}
