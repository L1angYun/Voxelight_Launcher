// SPDX-License-Identifier: GPL-3.0-only
import { AnimatePresence, motion, useIsPresent } from "motion/react";
import { X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { IconButton } from "../../components/ui/Button";
import { MOTION, motionDuration } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import type { DraftImage } from "./useImageDraft";

export interface Preview { url: string; label: string }

interface StripProps {
  images: readonly DraftImage[];
  onView: (image: Preview) => void;
  onRemove?: (id: number) => void;
}

function Thumbnail({ image, number, onView, onRemove }: Omit<StripProps, "images"> & {
  image: DraftImage; number: number;
}) {
  const { t } = useTranslation();
  const { tier } = useMotionTier();
  const present = useIsPresent();
  const label = t("shell:assistant.images.name", { number });
  return (
    <motion.div className="vx-lumen-image" inert={!present}
      initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      layout={tier === "full" && onRemove ? "position" : false}
      transition={{ duration: motionDuration(tier, present ? "content" : "exit"), ease: MOTION.ease }}>
      <button className="vx-lumen-image__view" type="button"
        aria-label={t("shell:assistant.images.view", { number })}
        onClick={() => onView({ url: image.url, label })}>
        <img src={image.url} alt={label} draggable={false} loading={onRemove ? "eager" : "lazy"} />
      </button>
      {onRemove && <IconButton size="sm" icon={<X />}
        label={t("shell:assistant.images.remove", { number })} onClick={() => onRemove(image.id)} />}
    </motion.div>
  );
}

export function ImageStrip({ images, onView, onRemove }: StripProps) {
  return (
    <div className="vx-lumen-images">
      <AnimatePresence initial={false}>
        {images.map((image, index) => <Thumbnail key={image.id} image={image} number={index + 1}
          onView={onView} onRemove={onRemove} />)}
      </AnimatePresence>
    </div>
  );
}
