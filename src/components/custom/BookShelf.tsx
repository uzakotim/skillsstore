import { LucideNotebook } from "lucide-react";
import { useEffect, useRef, useState } from "react";

interface Book {
  id: string;
  title: string;
}

// Generate a deterministic color from a string
function colorFromTitle(title: string): {
  spine: string;
  cover: string;
  accent: string;
} {
  // Create a deterministic hash from the title
  let hash = 0;

  for (let i = 0; i < title.length; i++) {
    hash = (hash * 31 + title.charCodeAt(i)) | 0;
  }

  // Convert hash into a deterministic hue
  const hue = Math.abs(hash) % 360;

  // Slightly vary saturation/lightness based on the hash
  const saturation = 45 + (Math.abs(hash >> 8) % 20); // 45–64%
  const lightness = 25 + (Math.abs(hash >> 16) % 12); // 25–36%

  const spine = `hsl(${hue}, ${saturation}%, ${lightness}%)`;
  const cover = `hsl(${hue}, ${saturation + 5}%, ${lightness + 8}%)`;
  const accent = `hsl(${hue}, ${Math.min(saturation + 15, 85)}%, ${Math.min(lightness + 35, 75)}%)`;

  return {
    spine,
    cover,
    accent,
  };
}
function BookSpine({
  book,
  isSelected,
  isDragging = false,
  shiftX = 0,
  onClick,
  onPointerDown,
  wrapperRef,
  isNew = false,
}: {
  book: Book;
  isSelected: boolean;
  isDragging?: boolean;
  shiftX?: number;
  onClick: () => void;
  onPointerDown: (e: React.PointerEvent<HTMLDivElement>) => void;
  wrapperRef: (el: HTMLDivElement | null) => void;
  isNew?: boolean;
}) {
  const [hovered, setHovered] = useState(false);
  const colors = colorFromTitle(book.title);
  const shortTitle = book.title.length > 18 ? book.title.slice(0, 18) + "…" : book.title;

  return (
    <div
      ref={wrapperRef}
      className={`book-spine-wrapper ${isSelected ? "selected" : ""} ${isDragging ? "dragging" : ""} ${isNew ? "book-new" : ""}`}
      style={{
        transform: shiftX !== 0 ? `translateX(${shiftX}px)` : undefined,
      }}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      onPointerDown={onPointerDown}
      onClick={onClick}
      title={book.title}
    >
      <div
        className="book-spine"
        style={{
          background: `linear-gradient(to right, ${colors.spine}, ${colors.cover})`,
          boxShadow: isDragging
            ? `0 -10px 26px ${colors.accent}77, 0 8px 18px rgba(0,0,0,0.35)`
            : isSelected
              ? `0 -8px 24px ${colors.accent}66, 0 4px 12px rgba(0,0,0,0.3)`
              : hovered
                ? `0 -6px 16px ${colors.accent}44, 0 2px 8px rgba(0,0,0,0.2)`
                : "0 2px 4px rgba(0,0,0,0.15)",
          transform: isDragging
            ? "translateY(-12px) scale(1.04)"
            : isSelected
              ? "translateY(-10px) scaleY(1.03)"
              : hovered
                ? "translateY(-6px)"
                : "translateY(0)",
        }}
      >
        {/* Spine highlight */}
        <div className="spine-highlight" />
        {/* Title text */}
        <span className="spine-title" style={{ color: colors.accent }}>
          {shortTitle}
        </span>
        {/* Bottom decoration */}
        <div className="spine-bottom" style={{ background: colors.spine }} />
      </div>
      {/* Shadow under book */}
      <div
        className="book-shadow"
        style={{ opacity: isDragging ? 0.45 : isSelected ? 0.5 : hovered ? 0.35 : 0.2 }}
      />
    </div>
  );
}

interface DragState {
  bookId: string;
  initialIndex: number;
  targetIndex: number;
  dx: number;
  slotStep: number;
}

interface BookShelfProps {
  books: Book[];
  selectedBookId: string;
  onSelectBook: (id: string) => void;
  onDeleteBook: () => void;
  onReorderBooks?: (books: Book[]) => void;
  isUploading?: boolean;
  newBookId?: string | null;
  hasExtractedConcepts?: boolean;
  onExportNotes?: () => void;
  isExporting?: boolean;
}

export default function BookShelf({
  books,
  selectedBookId,
  onSelectBook,
  onDeleteBook,
  onReorderBooks,
  isUploading = false,
  newBookId = null,
  hasExtractedConcepts = false,
  onExportNotes,
  isExporting = false,
}: BookShelfProps) {
  const itemRefs = useRef<Map<string, HTMLDivElement>>(new Map());
  const didDragRef = useRef(false);
  const cleanupRef = useRef<(() => void) | null>(null);
  const [dragState, setDragState] = useState<DragState | null>(null);

  useEffect(() => {
    return () => {
      cleanupRef.current?.();
    };
  }, []);

  const handleBookPointerDown = (
    e: React.PointerEvent<HTMLDivElement>,
    bookId: string,
    initialIndex: number
  ) => {
    if (e.button !== 0 || books.length < 2) return;

    cleanupRef.current?.();
    didDragRef.current = false;

    const startX = e.clientX;
    const startY = e.clientY;
    const centers = books.map((b) => {
      const el = itemRefs.current.get(b.id);
      if (!el) return 0;
      const rect = el.getBoundingClientRect();
      return rect.left + rect.width / 2;
    });
    const slotStep = centers.length >= 2 ? Math.max(centers[1] - centers[0], 32) : 35;

    let isDragging = false;
    let latestTargetIndex = initialIndex;

    const onPointerMove = (moveEvent: PointerEvent) => {
      const dx = moveEvent.clientX - startX;
      const dy = moveEvent.clientY - startY;

      if (!isDragging) {
        if (Math.hypot(dx, dy) <= 5) return;
        isDragging = true;
        didDragRef.current = true;
      }

      const dragCenter = centers[initialIndex] + dx;
      let targetIndex = initialIndex;
      let bestDist = Infinity;
      for (let i = 0; i < centers.length; i++) {
        const dist = Math.abs(dragCenter - centers[i]);
        if (dist < bestDist) {
          bestDist = dist;
          targetIndex = i;
        }
      }

      latestTargetIndex = targetIndex;
      setDragState({
        bookId,
        initialIndex,
        targetIndex,
        dx,
        slotStep,
      });
    };

    const finishDrag = () => {
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerup", finishDrag);
      window.removeEventListener("pointercancel", finishDrag);
      cleanupRef.current = null;

      if (isDragging && latestTargetIndex !== initialIndex) {
        const reordered = [...books];
        const [moved] = reordered.splice(initialIndex, 1);
        reordered.splice(latestTargetIndex, 0, moved);
        onReorderBooks?.(reordered);
      }

      setDragState(null);
      if (isDragging) {
        setTimeout(() => {
          didDragRef.current = false;
        }, 0);
      }
    };

    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", finishDrag);
    window.addEventListener("pointercancel", finishDrag);
    cleanupRef.current = () => {
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerup", finishDrag);
      window.removeEventListener("pointercancel", finishDrag);
    };
  };

  return (
    <div className="bookshelf-container">
      <div className="bookshelf-label">
        <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
          <path d="M4 19.5v-15A2.5 2.5 0 0 1 6.5 2H20v20H6.5a2.5 2.5 0 0 1 0-5H20" />
        </svg>
        Your Library
        <span className="bookshelf-count">{books.length}</span>
      </div>

      <div className="bookshelf">
        {/* Shelf wood */}
        <div className="shelf-surface">
          {/* Books */}
          <div className="books-row">
            {books.length === 0 && !isUploading && (
              <div className="empty-shelf-msg">
                <span>Upload a PDF to place it on your shelf →</span>
              </div>
            )}

            {books.map((book, index) => {
              const isDraggingThis = dragState?.bookId === book.id;
              let shiftX = 0;
              if (dragState) {
                if (isDraggingThis) {
                  shiftX = dragState.dx;
                } else if (
                  dragState.initialIndex < dragState.targetIndex &&
                  index > dragState.initialIndex &&
                  index <= dragState.targetIndex
                ) {
                  shiftX = -dragState.slotStep;
                } else if (
                  dragState.initialIndex > dragState.targetIndex &&
                  index >= dragState.targetIndex &&
                  index < dragState.initialIndex
                ) {
                  shiftX = dragState.slotStep;
                }
              }

              return (
                <BookSpine
                  key={book.id}
                  book={book}
                  isSelected={selectedBookId === book.id}
                  isDragging={isDraggingThis}
                  shiftX={shiftX}
                  wrapperRef={(el) => {
                    if (el) {
                      itemRefs.current.set(book.id, el);
                    } else {
                      itemRefs.current.delete(book.id);
                    }
                  }}
                  onPointerDown={(e) => handleBookPointerDown(e, book.id, index)}
                  onClick={() => {
                    if (didDragRef.current) return;
                    onSelectBook(selectedBookId === book.id ? "" : book.id);
                  }}
                  isNew={newBookId === book.id}
                />
              );
            })}

            {/* Ghost book while uploading */}
            {isUploading && (
              <div className="book-uploading-ghost">
                <div className="ghost-spine">
                  <div className="ghost-shimmer" />
                </div>
                <div className="ghost-label">Indexing...</div>
              </div>
            )}
          </div>
          <div className="shelf-edge" />
        </div>
      </div>

      {/* Selected book actions */}
      {selectedBookId && (
        <div className="selected-book-actions">
          <span className="selected-book-name">
            📖 {books.find(b => b.id === selectedBookId)?.title}
          </span>
          {hasExtractedConcepts && (
            <button
              className="export-notes-btn"
              onClick={onExportNotes}
              disabled={isExporting}
              title="Export concepts as markdown notes for Notes app"
            >
              <LucideNotebook className="w-3 h-3" />
              {isExporting ? "Exporting..." : "Export notes"}
            </button>
          )}
          <button className="delete-book-btn" onClick={onDeleteBook} title="Remove book from shelf">
            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <path d="M3 6h18" /><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6" />
              <path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2" />
            </svg>
            Remove
          </button>
        </div>
      )}
    </div>
  );
}
