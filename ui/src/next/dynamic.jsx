// `next/dynamic`: a component whose code is loaded when it is first shown.
import { lazy, Suspense } from "react";

export default function dynamic(load, { loading: Loading } = {}) {
  const Loaded = lazy(async () => {
    const found = await load();
    return { default: found.default ?? found };
  });
  return function Dynamic(props) {
    return (
      <Suspense fallback={Loading ? <Loading /> : null}>
        <Loaded {...props} />
      </Suspense>
    );
  };
}
