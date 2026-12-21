import {useControlLabels} from "./ControlLabels";
import {clsx} from "clsx";
import {forwardRef, useState, useCallback, useEffect, useRef} from "react";
import {Minus, Plus} from "@phosphor-icons/react";

export interface NumberStepperProps {
	value: number;
	onChange: (value: number) => void;
	min?: number;
	max?: number;
	step?: number;
	allowFloat?: boolean;
	disabled?: boolean;
	className?: string;
	showProgress?: boolean;
	label?: string;
	description?: string;
	suffix?: string;
}

const NumberStepper = forwardRef<HTMLDivElement, NumberStepperProps>(
	(
		{
			value,
			onChange,
			min = 0,
			max,
			step = 1,
			allowFloat = false,
			disabled = false,
			className,
			showProgress = false,
			label,
			description,
			suffix,
		},
		ref,
	) => {
		const labels = useControlLabels();
		const display = useRef<HTMLSpanElement>(null);
		const restoreFocus = useRef(false);
		const [editing, setEditing] = useState(false);
		const [inputValue, setInputValue] = useState("");
		const inputRef = useRef<HTMLInputElement>(null);

		useEffect(() => {
			if (!editing && restoreFocus.current) {
				restoreFocus.current = false;
				display.current?.focus();
			}
			if (editing && inputRef.current) {
				inputRef.current.focus();
				inputRef.current.select();
			}
		}, [editing]);

		const clampValue = useCallback(
			(v: number) => {
				let clamped = Math.max(min, v);
				if (max !== undefined) clamped = Math.min(max, clamped);
				return clamped;
			},
			[min, max],
		);

		const handleDecrement = () => {
			const newValue = allowFloat
				? clampValue(value - step)
				: clampValue(Math.floor(value - step));
			onChange(newValue);
		};

		const handleIncrement = () => {
			const newValue = allowFloat
				? clampValue(value + step)
				: clampValue(Math.ceil(value + step));
			onChange(newValue);
		};

		const startEditing = () => {
			if (disabled) return;
			setInputValue(String(value));
			setEditing(true);
		};

		const commitInput = () => {
			const parsed = allowFloat ? parseFloat(inputValue) : parseInt(inputValue, 10);
			if (!disabled && Number.isFinite(parsed)) {
				onChange(clampValue(parsed));
			}
			setEditing(false);
		};

		// An empty range (max === min) would divide by zero; it is always full.
		const progress =
			max === undefined ? undefined : max > min ? ((value - min) / (max - min)) * 100 : 100;

		return (
			<div ref={ref} className={clsx("flex flex-col gap-1", className)}>
				{(label || description) && (
					<div className="flex flex-col gap-0.5">
						{label && <span className="text-sm font-medium text-ink">{label}</span>}
						{description && <span className="text-xs text-ink-faint">{description}</span>}
					</div>
				)}
				<div role="group" aria-label={label || labels.value} className="flex w-fit items-center bg-app-dark-box border border-app-line rounded-lg p-1 gap-2">
					<button
						type="button"
						aria-label={labels.decrease}
						onClick={handleDecrement}
						disabled={disabled || value <= min}
						className={clsx(
							"flex h-8 w-8 items-center justify-center rounded-md border border-app-line bg-app-box",
							"hover:bg-app-hover disabled:opacity-50 disabled:cursor-not-allowed",
							"focus:outline-none focus:ring-2 focus:ring-accent",
						)}
					>
						<Minus className="size-4 text-ink" />
					</button>
					{editing ? (
						<input
							ref={inputRef}
							aria-label={label || labels.value}
							disabled={disabled}
							type="text"
							inputMode="decimal"
							value={inputValue}
							onChange={(e) => setInputValue(e.target.value)}
							onBlur={() => { if (!restoreFocus.current) commitInput(); }}
							onKeyDown={(e) => {
								if (e.key !== "Enter" && e.key !== "Escape") return;
								e.preventDefault();
								e.stopPropagation();
								restoreFocus.current = true;
								if (e.key === "Enter") commitInput();
								else setEditing(false);
							}}
							className="min-w-[3rem] w-[4rem] rounded-md focus:ring-2 focus:ring-accent bg-transparent text-center text-sm font-medium text-ink outline-none"
						/>
					) : (
						<span
							ref={display}
							role="spinbutton"
							tabIndex={disabled ? -1 : 0}
							aria-label={label || labels.value}
							aria-disabled={disabled}
							aria-valuemin={min}
							aria-valuemax={max}
							aria-valuenow={value}
							aria-valuetext={suffix ? `${value}${suffix}` : undefined}
							className="min-w-[3rem] rounded-md text-center text-sm font-medium text-ink cursor-text select-none focus-visible:ring-2 focus-visible:ring-accent"
							onDoubleClick={startEditing}
							onKeyDown={(event) => {
								if (disabled) return;
								switch (event.key) {
									case "ArrowUp": handleIncrement(); break;
									case "ArrowDown": handleDecrement(); break;
									case "Home": onChange(min); break;
									case "End": if (max !== undefined) onChange(max); break;
									case "Enter":
									case " ": startEditing(); break;
									default: return;
								}
								event.preventDefault();
								event.stopPropagation();
							}}
						>
							{allowFloat ? value.toFixed(1) : value}{suffix}
						</span>
					)}
					<button
						type="button"
						aria-label={labels.increase}
						onClick={handleIncrement}
						disabled={disabled || (max !== undefined && value >= max)}
						className={clsx(
							"flex h-8 w-8 items-center justify-center rounded-md border border-app-line bg-app-box",
							"hover:bg-app-hover disabled:opacity-50 disabled:cursor-not-allowed",
							"focus:outline-none focus:ring-2 focus:ring-accent",
						)}
					>
						<Plus className="size-4 text-ink" />
					</button>
				</div>
				{showProgress && progress !== undefined && (
					<div className="h-1 w-full overflow-hidden rounded-full bg-app-line">
						<div
							className="h-full bg-accent transition-[width] duration-200"
							style={{width: `${progress}%`}}
						/>
					</div>
				)}
			</div>
		);
	},
);

NumberStepper.displayName = "NumberStepper";

export {NumberStepper};
