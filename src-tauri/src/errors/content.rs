//! What local content (screenshots, resource files, data packs) can refuse.

pub const SCREENSHOT_INVALID: &str = "screenshot.invalid";
pub const SCREENSHOT_TOO_LARGE: &str = "screenshot.tooLarge";

pub(crate) const WORLD_RESERVED_NAME: &str = "world.reservedName";
pub(crate) const DATAPACK_INVALID: &str = "datapack.invalid";
pub(crate) const DATAPACK_EXISTS: &str = "datapack.exists";
pub(crate) const DATAPACK_NOT_FOUND: &str = "datapack.notFound";
pub(crate) const DATAPACK_MANIFEST_CONFLICT: &str = "datapack.manifestConflict";

pub(crate) const RESOURCE_EXISTS_SUFFIX: &str = " 已存在，未覆盖现有资源";
pub(crate) const RESOURCE_NOT_ZIP_SUFFIX: &str = " 不是有效的 JAR/ZIP";
pub(crate) const RESOURCE_TYPE_UNKNOWN_SUFFIX: &str = " 不是可识别的模组、资源包或光影包，请选择对应分类后再导入";
