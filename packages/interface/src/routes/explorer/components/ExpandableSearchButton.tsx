import { useState, useRef, useEffect } from "react";
import { motion, AnimatePresence } from "framer-motion";
import { MagnifyingGlass } from "@phosphor-icons/react";
import { CircleButton, SearchBar } from "@wingdrive/primitives";
import { useTranslation } from "../../../i18n";

interface ExpandableSearchButtonProps {
	value: string;
	onChange: (value: string) => void;
	onClear: () => void;
 onSubmit?: () => void;
	placeholder?: string;
	onExpandedChange?: (expanded: boolean) => void;
	/** Opens the field, with the cursor in it, as soon as the button appears. */
	defaultExpanded?: boolean;
}

export function ExpandableSearchButton({
	value,
	onChange,
	onClear,
 onSubmit,
	placeholder,
	onExpandedChange,
	defaultExpanded = false,
}: ExpandableSearchButtonProps) {
	const { t } = useTranslation("explorer");
	const [isExpanded, setIsExpanded] = useState(defaultExpanded);
	useEffect(() => onExpandedChange?.(isExpanded), [isExpanded, onExpandedChange]);
	const containerRef = useRef<HTMLDivElement>(null);
	const inputRef = useRef<HTMLInputElement>(null);

	// Expand if there's a value. Clearing from outside the field (the search
	// toolbar's Clear Search) collapses it; while the field has focus it stays
	// open so the user can type a new query.
	useEffect(() => {
		if (value) {
			setIsExpanded(true);
		} else if (document.activeElement !== inputRef.current) {
			setIsExpanded(false);
		}
	}, [value]);

	// Collapse when clicking outside
	useEffect(() => {
		const handleClickOutside = (event: MouseEvent) => {
			if (
				containerRef.current &&
				!containerRef.current.contains(event.target as Node) &&
				isExpanded &&
				!value
			) {
				setIsExpanded(false);
			}
		};

		if (isExpanded) {
			document.addEventListener("mousedown", handleClickOutside);
			return () => {
				document.removeEventListener("mousedown", handleClickOutside);
			};
		}
	}, [isExpanded, value]);

	// Handle button click
	const handleButtonClick = () => {
		setIsExpanded(true);
	};

	// Focus input after animation completes
	const handleAnimationComplete = () => {
		if (isExpanded && inputRef.current) {
			inputRef.current.focus();
		}
	};

	// Handle input blur - collapse if empty
	const handleBlur = () => {
		if (!value) {
			setIsExpanded(false);
		}
	};

	return (
		<div onKeyDownCapture={(e)=>{if(e.key==='Enter' && !e.nativeEvent.isComposing && e.target===inputRef.current) onSubmit?.();}} ref={containerRef} data-search-open={isExpanded ? "" : undefined}>
			<motion.div
				animate={{
					width: isExpanded ? 256 : 32, // w-64 = 256px, button = 32px
				}}
				transition={{ duration: 0.2, ease: [0.25, 1, 0.5, 1] }}
				className="overflow-hidden @max-[540px]/toolbar:max-w-48"
				onAnimationComplete={handleAnimationComplete}
			>
				<AnimatePresence mode="wait" initial={false}>
					{!isExpanded ? (
						<motion.div
							key="button"
							initial={{ opacity: 0 }}
							animate={{ opacity: 1 }}
							exit={{ opacity: 0 }}
							transition={{ duration: 0.15 }}
						>
							<CircleButton
								icon={MagnifyingGlass}
								onClick={handleButtonClick}
								title={t("topBar.search")}
							/>
						</motion.div>
					) : (
						<motion.div
							key="searchbar"
							initial={{ opacity: 0 }}
							animate={{ opacity: 1 }}
							exit={{ opacity: 0 }}
							transition={{ duration: 0.15 }}
						>
							<SearchBar
								ref={inputRef}
								value={value}
								onChange={onChange}
								onClear={onClear}
							placeholder={placeholder ?? t("search.placeholder")}
								className="w-64 @max-[540px]/toolbar:w-48"
								onKeyDown={(event) => {
									if (event.key === "Escape") {
										event.stopPropagation();
										onClear();
										inputRef.current?.focus();
									}
								}}
								onBlur={handleBlur}
								autoFocus
							/>
						</motion.div>
					)}
				</AnimatePresence>
			</motion.div>
		</div>
	);
}
