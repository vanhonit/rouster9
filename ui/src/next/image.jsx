// `next/image` with `images.unoptimized`, as next.config.mjs has it: a plain lazy image.
export default function Image({ priority, unoptimized: _unoptimized, quality: _quality, style, alt = "", ...rest }) {
  return (
    <img
      loading={priority ? undefined : "lazy"}
      decoding="async"
      {...rest}
      alt={alt}
      style={{ color: "transparent", ...style }}
    />
  );
}
