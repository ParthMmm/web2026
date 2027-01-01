/* Builds the site with the visit count switched on, for count.test.ts. The
   switch stays a constant in the source, so no setting can turn it on. */
import config from "../../astro.config.mjs";

const OFF = "export const COUNTING = false;";

export default {
  ...config,
  vite: {
    ...config.vite,
    plugins: [
      ...(config.vite?.plugins ?? []),
      {
        name: "counting-on",
        /**
         * @param {string} code - The source of a file.
         * @param {string} id - The path of that file.
         */
        transform: (code, id) => {
          if (!id.endsWith("/src/lib/count/count.ts")) {
            return null;
          }

          if (!code.includes(OFF)) {
            throw new Error(`count.ts has no line "${OFF}" to switch on.`);
          }

          return code.replace(OFF, "export const COUNTING = true;");
        },
      },
    ],
  },
};
