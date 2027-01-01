import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";

/**
 * The brief's Markdown. The model writes it from mail and messages other people
 * sent, so links are plain text, images are left out and HTML shows as text.
 */
export function BriefText({ content }: { content: string }) {
  return (
    <ReactMarkdown
      remarkPlugins={[remarkGfm]}
      components={{
        a: ({ children }) => <span>{children}</span>,
        img: ({ alt }) => <span>{alt ?? ""}</span>,
      }}
    >
      {content}
    </ReactMarkdown>
  );
}
