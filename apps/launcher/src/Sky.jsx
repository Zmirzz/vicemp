import React from "react";

// A fixed seed keeps the skyline and its reflection aligned across renders.
function city(seed, far) {
  const rand = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  const blocks = [];
  for (let x = 0; x < 1300;) {
    const w = 20 + Math.floor(rand() * 54),
      h = 22 + Math.floor(rand() * (far ? 96 : 138)) * (x > 550 ? 1 : 0.5);
    const top = 292 - h,
      windows = [];
    for (let i = 6; i < w - 6; i += 7)
      for (let y = top + 8; y < 286; y += 8)
        if (rand() > 0.59)
          windows.push(
            <rect
              key={i + "-" + y}
              x={i}
              y={y}
              width={4}
              height={2}
              fill={rand() > 0.42 ? "#ffc38b" : "#9cbbff"}
              opacity={rand()}
            />,
          );
    blocks.push(
      <g key={x} transform={"translate(" + x + " 0)"}>
        <rect width={w} y={top} height={h + 1} fill={far ? "#914c75" : "#292449"} />
        <rect width={w * 0.26} y={top} height={h + 1} fill="#140f36" opacity=".55" />
        {h > 110 && (
          <>
            <rect x={w * 0.3} width={w * 0.4} y={top - 9} height="9" fill="#262446" />
            <path stroke="#262446" d={"M" + w * 0.5 + " " + top + "v-33"} />
            <circle cx={w * 0.5} cy={top - 33} r="1.6" fill="#ff7979" />
          </>
        )}
        {windows}
      </g>,
    );
    x += w + 2;
  }
  return blocks;
}
const far = city(111, true),
  near = city(1193, false);
function Palm({ x, y, scale }) {
  return (
    <g transform={"translate(" + x + " " + y + ") scale(" + scale + ")"} fill="#100f23">
      <path d="M-50 330 Q-64 132 0 0 Q-44 152 -25 330Z" />
      {[-148, -110, -70, -36, 3, 44, 78, 116].map((a, i) => (
        <path
          key={a}
          transform={"rotate(" + a + ") scale(" + (i % 2 ? 0.83 : 1) + ")"}
          d="M0 0Q52 -68 142 -7Q124 -15 114 -12L95 -23L102 -12L79 -23L85 -11L65 -23L70 -10L57 -20L59 -10Q23 -16 0 5Z"
        />
      ))}
    </g>
  );
}
export default React.memo(function Sky() {
  return (
    <svg className="sky" viewBox="0 0 1280 420" preserveAspectRatio="xMidYMid slice" aria-hidden="true">
      <defs>
        <linearGradient id="dusk" x2="0" y2="1">
          <stop stopColor="#383475" />
          <stop offset=".33" stopColor="#bd5b89" />
          <stop offset=".7" stopColor="#ff9967" />
          <stop offset=".71" stopColor="#a9547e" />
          <stop offset="1" stopColor="#232246" />
        </linearGradient>
        <linearGradient id="sun" x2="0" y2="1">
          <stop stopColor="#fff4b1" />
          <stop offset="1" stopColor="#ff9056" />
        </linearGradient>
        <linearGradient id="shade">
          <stop stopColor="#111126" />
          <stop offset=".58" stopColor="#16142a" stopOpacity=".09" />
          <stop offset="1" stopColor="#251636" stopOpacity="0" />
        </linearGradient>
        <g id="skyline">
          {far}
          {near}
        </g>
      </defs>
      <rect width="1280" height="420" fill="url(#dusk)" />
      <circle cx="887" cy="199" r="151" fill="#ff946c" opacity=".2" />
      <circle cx="887" cy="199" r="126" fill="url(#sun)" />
      {[0, 1, 2, 3, 4].map((i) => (
        <path key={i} d={"M750 " + (160 + i * 16) + "h280"} stroke="#ef8072" strokeWidth={2 + i} />
      ))}
      <path
        d="M550 103l150 -5 82 6 -105 5z M980 139l165 -7 120 8 -275 4z M470 62l130 -7 136 6z"
        fill="#ffa1ab"
        opacity=".36"
      />
      <use href="#skyline" />
      <use href="#skyline" transform="translate(0 451) scale(1 -.54)" opacity=".42" />
      {Array.from({ length: 92 }, (_, i) => (
        <path
          key={i}
          stroke={i % 3 ? "#ffba94" : "#b4ceff"}
          opacity={0.22 + (i % 5) * 0.09}
          d={"M" + (530 + ((i * 137) % 730)) + " " + (296 + ((i * 23) % 120)) + "h" + ((i * 31) % 97)}
        />
      ))}
      <path
        d="M445 328Q850 268 1300 324M650 309v60M988 303v55M1150 312v65"
        stroke="#18162d"
        fill="none"
        strokeWidth="9"
      />
      <Palm x={1150} y={73} scale={1.31} />
      <Palm x={1260} y={170} scale={0.88} />
      <path fill="#100f23" d="M0 374Q410 354 807 413Q1140 368 1280 337V420H0Z" />
      <rect width="1280" height="420" fill="url(#shade)" />
    </svg>
  );
});
