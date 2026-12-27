/** 收起 / 展开侧栏的图标（共享图标集里没有）：一块面板，左边一道竖线。描边跟 `currentColor`。 */
export function SidebarIcon({ size = 16 }: { size?: number }) {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <line x1="9" x2="9" y1="4" y2="20" />
    </svg>
  );
}
