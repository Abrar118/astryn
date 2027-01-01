import { memo } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";

function webAddress(raw: string): string {
  return /^https?:\/\//i.test(raw) ? raw : "";
}

const COMPONENTS: Components = {
  a: ({ href, children }) =>
    href ? (
      <a href={href} target="_blank" rel="noreferrer noopener">
        {children}
      </a>
    ) : (
      <span>{children}</span>
    ),
  img: ({ alt }) => <span>{alt ?? ""}</span>,
};

/**
 * An answer's Markdown. The model writes from mail and messages other people
 * sent, so only web links open, images are left out and HTML shows as text.
 */
export const ChatText = memo(function ChatText({ content }: { content: string }) {
  return (
    <div className="md">
      <ReactMarkdown remarkPlugins={[remarkGfm]} urlTransform={webAddress} components={COMPONENTS}>
        {content}
      </ReactMarkdown>
    </div>
  );
});
