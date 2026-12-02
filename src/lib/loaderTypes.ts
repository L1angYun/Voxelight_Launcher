export type Loader = "vanilla" | "fabric" | "quilt" | "forge" | "neoforge" | "optifine";

export interface LoaderVersion {
  id: string;
  stable: boolean;
  recommended?: boolean;
}
