import { Button } from "@/components/ui/button";
import { X } from "lucide-react";

import { useEffect } from "react";
import { createPortal } from "react-dom";

export const Modal = ({
    isOpen,
    onClose,
    children,
}: {
    isOpen: boolean;
    onClose: () => void;
    children: React.ReactNode;
}) => {
    useEffect(() => {
        if (!isOpen) return;
        document.body.style.overflow = "hidden";
        return () => {
            document.body.style.overflow = "";
        };
    }, [isOpen]);

    if (!isOpen) return null;

    return createPortal(
        <div className="fixed inset-0 z-50 flex items-center justify-center p-4">
            <div className="fixed inset-0 bg-black/50" onClick={onClose} />
            <div className="relative z-10 bg-white p-10 rounded-lg shadow-lg max-w-[60%] max-h-[90vh] overflow-y-auto">
                {children}
            </div>
        </div>,
        document.body
    );
};

export const ModalHeader = ({ children, onClose }: { children: React.ReactNode; onClose: () => void }) => {
    return <div className="flex items-center border-b border-border pb-4 justify-between concept-card-title" >
        {children}
        <Button variant="ghost" onClick={() => onClose()}>
            <X className="w-4 h-4" />
        </Button>
    </div>;
};

export const ModalBody = ({ children }: { children: React.ReactNode }) => {
    return <div className="mt-2 text-gray-500 flex-1 text-sm text-justify">{children}</div>;
};

export const ModalTitle = ({ children }: { children: React.ReactNode }) => {
    return <div className="mt-0">{children}</div>;
}