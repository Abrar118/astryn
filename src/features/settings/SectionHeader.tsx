/** Page heading + one-line description at the top of every settings section. */
export function SectionHeader({ title, description }: { title: string; description: string }) {
  return (
    <header className="flex flex-col gap-1.5">
      <h1 className="text-[26px] font-semibold leading-[1.2] tracking-[-0.03em] text-foreground">{title}</h1>
      <p className="text-[13.5px] text-muted-foreground">{description}</p>
    </header>
  );
}
