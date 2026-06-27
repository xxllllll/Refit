import { useTheme } from "@/lib/theme";
import { cn } from "@/lib/utils";

/**
 * DockerDog has two faithful identities that switch with the theme:
 *   - Light "Fetch": a friendly, rounded pup holding a tennis ball (the ball is
 *     the brand's status dot). Warm coral. Drawn with the Outfit personality.
 *   - Dark "Sentinel": a sharp geometric guard-dog head whose ears read as
 *     container arrows and whose face bars read as image layers. Signal-green.
 *
 * Both marks are self-contained multi-tone SVGs (not currentColor) because each
 * carries its own little color story. Pick by the resolved theme.
 */

function FetchMark({ className, style }: { className?: string; style?: React.CSSProperties }) {
  return (
    <svg viewBox="0 0 64 64" fill="none" className={className} style={style} aria-hidden="true">
      <rect x="4" y="6" width="56" height="56" rx="18" fill="#fff3ee" stroke="#ff5c2b" strokeWidth="2.5" />
      {/* ears */}
      <path d="M18 20 C12 18 10 26 14 31 L21 26 Z" fill="#ff5c2b" />
      <path d="M46 20 C52 18 54 26 50 31 L43 26 Z" fill="#ff5c2b" />
      {/* head */}
      <path d="M20 26 C20 18 44 18 44 26 L44 38 C44 47 36 51 32 51 C28 51 20 47 20 38 Z" fill="#ff7a4d" />
      {/* eyes */}
      <circle cx="27" cy="33" r="2.6" fill="#2a1408" />
      <circle cx="37" cy="33" r="2.6" fill="#2a1408" />
      {/* snout */}
      <ellipse cx="32" cy="41" rx="6" ry="4.6" fill="#ffd9c8" />
      <circle cx="32" cy="39.5" r="2.3" fill="#2a1408" />
      {/* the "fetch" ball */}
      <circle cx="49" cy="46" r="7" fill="#ff5c2b" />
      <path d="M43.5 43 Q49 47 54.2 43" stroke="#fff" strokeWidth="1.6" fill="none" />
      <path d="M44 49.5 Q49 45.5 54 49.5" stroke="#fff" strokeWidth="1.6" fill="none" />
    </svg>
  );
}

function SentinelMark({ className, style }: { className?: string; style?: React.CSSProperties }) {
  return (
    <svg viewBox="0 0 48 48" fill="none" className={className} style={style} aria-hidden="true">
      {/* ears — pointed, alert; double as container arrows */}
      <path d="M8 5 L19 15 L7 20 Z" fill="#22e09a" />
      <path d="M40 5 L29 15 L41 20 Z" fill="#22e09a" />
      {/* head */}
      <rect x="9" y="13" width="30" height="28" rx="9" fill="#0e1620" stroke="#22e09a" strokeWidth="2.4" />
      {/* image-layer bars */}
      <rect x="15" y="20" width="18" height="2.4" rx="1.2" fill="#22e09a" fillOpacity="0.55" />
      <rect x="15" y="25.5" width="18" height="2.4" rx="1.2" fill="#22e09a" fillOpacity="0.32" />
      {/* nose + snout */}
      <circle cx="30.5" cy="33" r="2.6" fill="#22e09a" />
      <rect x="20.5" y="35" width="7" height="4.4" rx="2.2" fill="#22e09a" />
    </svg>
  );
}

/** BrandMark renders the theme-appropriate dog mark at the given size. */
export function BrandMark({
  className,
  style,
}: {
  className?: string;
  style?: React.CSSProperties;
}) {
  const { resolved } = useTheme();
  return resolved === "dark" ? (
    <SentinelMark className={className} style={style} />
  ) : (
    <FetchMark className={className} style={style} />
  );
}

interface BrandProps {
  /** Pixel size of the square mark. */
  size?: number;
  /** Show the "DockerDog" wordmark next to the mark. */
  showWordmark?: boolean;
  /** Wordmark font size in px (defaults scale with `size`). */
  wordmarkSize?: number;
  className?: string;
}

/**
 * Brand renders the mark plus the "DockerDog" wordmark (Dog tinted in the theme
 * primary), using the theme's display font so the lockup matches the active
 * skin's personality.
 */
export function Brand({ size = 28, showWordmark = true, wordmarkSize, className }: BrandProps) {
  return (
    <div className={cn("flex items-center gap-2.5", className)}>
      <BrandMark style={{ width: size, height: size }} className="shrink-0" />
      {showWordmark && (
        <span
          className="font-display font-extrabold tracking-tight leading-none"
          style={{ fontSize: wordmarkSize ?? Math.round(size * 0.64) }}
        >
          Docker<span className="text-primary">Dog</span>
        </span>
      )}
    </div>
  );
}
